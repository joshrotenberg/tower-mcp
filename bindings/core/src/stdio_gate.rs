//! A handshake barrier for the engine's two-way stdio transport.
//!
//! `BidirectionalStdioTransport` dispatches every request on its own task as
//! it is read, so a request written right behind `initialize` can overtake it
//! and be refused as "not initialized" (see `bindings/ENGINE_PROPOSALS.md`).
//! The plain `StdioTransport` waits for the handshake. This gives the two-way
//! transport the same guarantee from outside: input passes through a pipe
//! that stops after an `initialize` request until the answer to it has been
//! written to stdout.
//!
//! The same pipe keeps handlers in order (`stdioOrderedDispatch`). The
//! official SDKs start the handler of each request in the order the requests
//! were read; with a task per request and a pool of threads, two requests
//! written back to back can reach the host language either way round. The
//! pipe therefore passes a request on only once the one before it has been
//! handed to the host ([`dispatched`]) or answered, with a short bound.

use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader, DuplexStream};
use tokio::sync::Notify;

#[derive(Default)]
struct Gate {
    /// True while an `initialize` answer is awaited: the writer only looks
    /// at what it writes during that window.
    armed: AtomicBool,
    /// The awaited request id, and the bytes of the output line
    /// being assembled.
    waiting: Mutex<(Value, Vec<u8>)>,
    released: Notify,
    /// True while the answer to [`INITIALIZED_PROBE`] is awaited: the writer
    /// keeps that one line from the client.
    hiding: AtomicBool,
    /// The awaited request is an ordinary one, held for its turn only:
    /// [`dispatched`] may release it as well as its answer.
    turn: AtomicBool,
}

/// How long the request after an ordinary one is held when that one is
/// neither handed to the host nor answered (a layer holds it, the client
/// cancelled it). Bounded so that such a request delays the next one, once,
/// and never wedges the connection.
const TURN: Duration = Duration::from_millis(200);

/// The gate of the stdio transport this process runs, for [`dispatched`].
static CURRENT: Mutex<Option<Weak<Gate>>> = Mutex::new(None);

/// Tell the gate that request `id` has been handed to the host language (its
/// handler is queued there, behind the handlers of every request read before
/// it). The request read after it may now pass. A no-op unless this process
/// serves stdio with `stdioOrderedDispatch`, and for any other request than
/// the one the gate is holding the line for.
pub fn dispatched(id: &tower_mcp::protocol::RequestId) {
    let Some(gate) = CURRENT.lock().unwrap().as_ref().and_then(Weak::upgrade) else {
        return;
    };
    if !(gate.turn.load(Ordering::Acquire) && gate.armed.load(Ordering::Acquire)) {
        return;
    }
    let id = match id {
        tower_mcp::protocol::RequestId::Number(n) => Value::from(*n),
        tower_mcp::protocol::RequestId::String(s) => Value::from(s.as_str()),
        // An id of a kind this file does not know: the bound ends the wait.
        _ => return,
    };
    let mine = gate.waiting.lock().unwrap().0 == id;
    // Checked again: the wait may have moved on to the next request.
    if mine && gate.turn.load(Ordering::Acquire) {
        gate.release();
    }
}

/// Id and method of the request the gate itself sends in behind the client's
/// `notifications/initialized`. The engine consumes client notifications, so
/// the language side would hear of the handshake only with the next request
/// it answers itself. This request (no such method: the router refuses it,
/// nothing else runs) is that next request, at once.
const INITIALIZED_PROBE: &str = "tower-mcp.initialized";

fn is_initialized_notification(line: &[u8]) -> bool {
    serde_json::from_slice::<Value>(line).is_ok_and(|frame| {
        frame.get("id").is_none()
            && frame.get("method").and_then(Value::as_str) == Some("notifications/initialized")
    })
}

/// The engine writes a request to the client that has no params as
/// `"params":null`. JSON-RPC allows an object, an array or no member at all,
/// and the SDKs leave it out: so does this. `message` is one whole message as
/// the transport writes it; only a top-level member can end one this way.
fn without_null_params(message: &[u8]) -> Option<Vec<u8>> {
    const NULL_PARAMS: &[u8] = br#","params":null}"#;
    // A writer in front of this one may hand the line over with its newline.
    let (message, end): (&[u8], &[u8]) = match message.strip_suffix(b"\n") {
        Some(line) => (line, b"}\n"),
        None => (message, b"}"),
    };
    let body = message.strip_suffix(NULL_PARAMS)?;
    Some([body, end].concat())
}

fn is_probe_answer(line: &[u8]) -> bool {
    serde_json::from_slice::<Value>(line).is_ok_and(|frame| {
        frame.get("method").is_none()
            && frame.get("id").and_then(Value::as_str) == Some(INITIALIZED_PROBE)
    })
}

impl Gate {
    /// End the wait for the awaited request, once.
    fn release(&self) {
        if self.armed.swap(false, Ordering::AcqRel) {
            self.released.notify_one();
        }
    }

    /// Wait until `flag` is cleared (each clearing is followed by a
    /// `released` notification), at most `limit`; cleared afterwards
    /// either way. A notification left over from an earlier wait only
    /// makes the loop look at the flag again.
    async fn wait(&self, flag: &AtomicBool, limit: Duration) {
        let deadline = tokio::time::Instant::now() + limit;
        while flag.load(Ordering::Acquire) {
            if tokio::time::timeout_at(deadline, self.released.notified())
                .await
                .is_err()
            {
                break;
            }
        }
        flag.store(false, Ordering::Release);
    }

    fn saw_output(&self, bytes: &[u8]) {
        let mut waiting = self.waiting.lock().unwrap();
        let (id, pending) = &mut *waiting;
        pending.extend_from_slice(bytes);
        while let Some(end) = pending.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = pending.drain(..=end).collect();
            let answered = serde_json::from_slice::<Value>(&line).is_ok_and(|frame| {
                (frame.get("result").is_some() || frame.get("error").is_some())
                    && frame.get("id").is_some_and(|got| got == id)
            });
            if answered {
                pending.clear();
                self.release();
                return;
            }
        }
    }
}

/// The id of `line` if it is a request, and whether that request is
/// `initialize`.
fn request_id(line: &[u8]) -> Option<(Value, bool)> {
    #[derive(serde::Deserialize)]
    struct Peek<'a> {
        #[serde(borrow, default)]
        method: Option<std::borrow::Cow<'a, str>>,
        #[serde(default)]
        id: Option<Value>,
    }
    let peek: Peek = serde_json::from_slice(line).ok()?;
    let method = peek.method?;
    let id = peek.id.filter(|id| id.is_number() || id.is_string())?;
    Some((id, method == "initialize"))
}

/// The id of `line` if it is an `initialize` request.
#[cfg(test)]
fn initialize_id(line: &[u8]) -> Option<Value> {
    request_id(line).and_then(|(id, initialize)| initialize.then_some(id))
}

/// Stdout written by a thread of its own, straight to the descriptor.
///
/// The host language's runtime may switch the pipe to non-blocking (Node does
/// when `process.stdout` is touched). `tokio::io::Stdout` then loses whatever
/// does not fit into the pipe at once; this waits for room instead. The
/// thread is also where a line from outside the transport is slotted in
/// (`inject`), on every platform.
mod out {
    use std::io;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll};

    use tokio::io::AsyncWrite;
    use tokio::sync::oneshot;

    enum Message {
        Data(Vec<u8>),
        /// A whole line from outside the transport (see `inject`).
        Line(Vec<u8>),
        Flush(oneshot::Sender<()>),
    }

    /// The running writer, for `inject`.
    static WRITER: Mutex<Option<mpsc::Sender<Message>>> = Mutex::new(None);

    /// Write `line` to stdout between two lines of the transport. False when
    /// no stdio transport with a gate is running.
    pub(crate) fn inject(mut line: Vec<u8>) -> bool {
        line.push(b'\n');
        let writer = WRITER.lock().unwrap();
        writer
            .as_ref()
            .is_some_and(|tx| tx.send(Message::Line(line)).is_ok())
    }

    pub(crate) struct Stdout {
        tx: mpsc::Sender<Message>,
        failed: Arc<AtomicBool>,
        flushing: Option<oneshot::Receiver<()>>,
    }

    #[cfg(not(unix))]
    fn write_all(bytes: &[u8]) -> io::Result<()> {
        use std::io::Write;
        let mut stdout = io::stdout().lock();
        stdout.write_all(bytes)?;
        stdout.flush()
    }

    #[cfg(unix)]
    fn write_all(mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            // SAFETY: the pointer and length describe `bytes`.
            let n = unsafe { libc::write(1, bytes.as_ptr().cast(), bytes.len()) };
            if n >= 0 {
                bytes = &bytes[n as usize..];
                continue;
            }
            let error = io::Error::last_os_error();
            match error.kind() {
                io::ErrorKind::Interrupted => {}
                io::ErrorKind::WouldBlock => {
                    let mut fd = libc::pollfd {
                        fd: 1,
                        events: libc::POLLOUT,
                        revents: 0,
                    };
                    // SAFETY: `fd` is a valid pollfd for the duration of the call.
                    unsafe { libc::poll(&mut fd, 1, -1) };
                }
                _ => return Err(error),
            }
        }
        Ok(())
    }

    pub(crate) fn stdout() -> Stdout {
        let (tx, rx) = mpsc::channel();
        *WRITER.lock().unwrap() = Some(tx.clone());
        let failed = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&failed);
        std::thread::Builder::new()
            .name("tower-mcp-stdout".into())
            .spawn(move || {
                let write = |bytes: &[u8]| {
                    if !flag.load(Ordering::Relaxed) && write_all(bytes).is_err() {
                        flag.store(true, Ordering::Relaxed);
                    }
                };
                // An injected line waits while the transport is inside a line.
                let (mut inside, mut held) = (false, Vec::new());
                for message in rx {
                    match message {
                        Message::Data(bytes) => {
                            write(&bytes);
                            inside = bytes.last().map_or(inside, |last| *last != b'\n');
                            if !inside {
                                held.drain(..).for_each(|line: Vec<u8>| write(&line));
                            }
                        }
                        Message::Line(line) if inside => held.push(line),
                        Message::Line(line) => write(&line),
                        Message::Flush(done) => {
                            let _ = done.send(());
                        }
                    }
                }
            })
            .expect("cannot start the stdout thread");
        Stdout {
            tx,
            failed,
            flushing: None,
        }
    }

    impl Stdout {
        fn check(&self) -> io::Result<()> {
            if self.failed.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            Ok(())
        }
    }

    impl AsyncWrite for Stdout {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            self.check()?;
            self.tx
                .send(Message::Data(buf.to_vec()))
                .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
            Poll::Ready(Ok(buf.len()))
        }

        fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            if self.flushing.is_none() {
                let (done, wait) = oneshot::channel();
                self.tx
                    .send(Message::Flush(done))
                    .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
                self.flushing = Some(wait);
            }
            let wait = self.flushing.as_mut().expect("set above");
            let _ = std::task::ready!(Pin::new(wait).poll(cx));
            self.flushing = None;
            Poll::Ready(self.check())
        }

        fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            self.poll_flush(cx)
        }
    }
}

use out::{Stdout, stdout};

/// Send the notification `method` straight to the stdio client, past the
/// engine. The engine delivers `notifications/resources/updated` only for
/// URIs subscribed through its own `resources/subscribe`, which accepts
/// static resources of its own tables only; a server that keeps the
/// subscriptions itself (see `RawMethodsSpec`) decides alone who is told.
/// False when this process does not serve stdio through the gate.
pub(crate) fn notify(method: &str, params: &Value) -> bool {
    let mut frame = serde_json::json!({ "jsonrpc": "2.0", "method": method });
    if !params.is_null() {
        frame["params"] = params.clone();
    }
    serde_json::to_vec(&frame).is_ok_and(out::inject)
}

/// Stdout, watched for the answer the gate waits for.
pub(crate) struct GateWriter {
    inner: Stdout,
    gate: Arc<Gate>,
    /// While `Gate::hiding`: the output line being assembled, and the
    /// complete lines that go on to `inner`.
    held: Vec<u8>,
    passed: Vec<u8>,
}

impl GateWriter {
    fn poll_pass(&mut self, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        while !self.passed.is_empty() {
            let written = ready!(Pin::new(&mut self.inner).poll_write(cx, &self.passed))?;
            self.passed.drain(..written);
        }
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for GateWriter {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let this = &mut *self;
        let hiding = this.gate.hiding.load(Ordering::Acquire);
        let without_null_params = without_null_params(buf);
        if hiding
            || without_null_params.is_some()
            || !this.held.is_empty()
            || !this.passed.is_empty()
        {
            // Line by line, so that the probe's answer can be left out.
            ready!(this.poll_pass(cx))?;
            let bytes = without_null_params.as_deref().unwrap_or(buf);
            if this.gate.armed.load(Ordering::Acquire) {
                this.gate.saw_output(bytes);
            }
            this.held.extend_from_slice(bytes);
            while let Some(end) = this.held.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = this.held.drain(..=end).collect();
                if this.gate.hiding.load(Ordering::Acquire) && is_probe_answer(&line) {
                    if this.gate.hiding.swap(false, Ordering::AcqRel) {
                        this.gate.released.notify_one();
                    }
                } else {
                    this.passed.extend_from_slice(&line);
                }
            }
            if !this.gate.hiding.load(Ordering::Acquire) {
                this.passed.append(&mut this.held);
            }
            if let Poll::Ready(Err(error)) = this.poll_pass(cx) {
                return Poll::Ready(Err(error));
            }
            return Poll::Ready(Ok(buf.len()));
        }
        let written = ready!(Pin::new(&mut self.inner).poll_write(cx, buf))?;
        if self.gate.armed.load(Ordering::Acquire) {
            self.gate.saw_output(&buf[..written]);
        }
        Poll::Ready(Ok(written))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        ready!(self.poll_pass(cx))?;
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        ready!(self.poll_pass(cx))?;
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Waits until a read of stdin would not fail with `WouldBlock`.
async fn stdin_readable() {
    #[cfg(unix)]
    let _ = tokio::task::spawn_blocking(|| {
        let mut fd = libc::pollfd {
            fd: 0,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `fd` is a valid pollfd for the duration of the call.
        unsafe { libc::poll(&mut fd, 1, -1) }
    })
    .await;
    #[cfg(not(unix))]
    tokio::time::sleep(Duration::from_millis(10)).await;
}

/// Stdin behind the gate, and stdout watched by it. Must be called inside a
/// tokio runtime; the pump task ends when stdin does or the reader is dropped.
/// `announce`: follow the client's `notifications/initialized` with
/// [`INITIALIZED_PROBE`] and hold further input until it is answered.
/// `ordered`: hold what follows any request until that request has been
/// handed to the host ([`dispatched`]) or answered, at most [`TURN`].
pub(crate) fn streams(announce: bool, ordered: bool) -> (DuplexStream, GateWriter) {
    let gate = Arc::new(Gate::default());
    *CURRENT.lock().unwrap() = ordered.then(|| Arc::downgrade(&gate));
    let (mut tx, rx) = tokio::io::duplex(64 * 1024);
    let pump = Arc::clone(&gate);
    tokio::spawn(async move {
        let mut stdin = BufReader::new(tokio::io::stdin());
        let mut line = Vec::new();
        let mut announce = announce;
        loop {
            line.clear();
            loop {
                match stdin.read_until(b'\n', &mut line).await {
                    // The host language's runtime may have switched the pipe
                    // to non-blocking (Node does when `process.stdin` is
                    // touched): that is not the end of input. What was read
                    // so far stays in `line`.
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => stdin_readable().await,
                    _ => break,
                }
            }
            if line.is_empty() {
                break;
            }
            // An `initialize` request is waited for until it is answered;
            // with `ordered`, any other request until it has had its turn.
            let held = request_id(&line).filter(|(_, initialize)| *initialize || ordered);
            if let Some((id, initialize)) = &held {
                *pump.waiting.lock().unwrap() = (id.clone(), Vec::new());
                pump.turn.store(!initialize, Ordering::Release);
                pump.armed.store(true, Ordering::Release);
            }
            if tx.write_all(&line).await.is_err() {
                break;
            }
            if let Some((_, initialize)) = held {
                // Bounded: a transport that never answers must not wedge
                // the connection for good.
                let limit = if initialize {
                    Duration::from_secs(30)
                } else {
                    TURN
                };
                pump.wait(&pump.armed, limit).await;
                pump.turn.store(false, Ordering::Release);
            }
            if announce && is_initialized_notification(&line) {
                announce = false;
                let probe = format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":\"{INITIALIZED_PROBE}\",\"method\":\"{INITIALIZED_PROBE}\"}}\n"
                );
                pump.hiding.store(true, Ordering::Release);
                if tx.write_all(probe.as_bytes()).await.is_err() {
                    break;
                }
                pump.wait(&pump.hiding, Duration::from_secs(30)).await;
            }
        }
        // Dropping `tx` is the end of input for the transport.
    });
    (
        rx,
        GateWriter {
            inner: stdout(),
            gate,
            held: Vec::new(),
            passed: Vec::new(),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_id_of_an_initialize_request_only() {
        assert_eq!(
            initialize_id(br#"{"jsonrpc":"2.0","id":7,"method":"initialize","params":{}}"#),
            Some(Value::from(7))
        );
        assert_eq!(
            initialize_id(br#"{"jsonrpc":"2.0","id":"a","method":"initialize"}"#),
            Some(Value::from("a"))
        );
        assert_eq!(
            initialize_id(br#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#),
            None
        );
        assert_eq!(
            initialize_id(br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#),
            None
        );
        assert_eq!(initialize_id(b"not json"), None);
    }

    #[test]
    fn knows_the_initialized_notification_and_the_answer_to_its_probe() {
        assert!(is_initialized_notification(
            br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
        ));
        assert!(!is_initialized_notification(
            br#"{"jsonrpc":"2.0","id":1,"method":"notifications/initialized"}"#
        ));
        assert!(!is_initialized_notification(
            br#"{"jsonrpc":"2.0","method":"notifications/cancelled"}"#
        ));
        assert!(is_probe_answer(
            br#"{"jsonrpc":"2.0","id":"tower-mcp.initialized","error":{"code":-32601,"message":"x"}}"#
        ));
        assert_eq!(
            without_null_params(br#"{"jsonrpc":"2.0","id":1,"method":"roots/list","params":null}"#)
                .as_deref(),
            Some(&br#"{"jsonrpc":"2.0","id":1,"method":"roots/list"}"#[..])
        );
        assert_eq!(
            without_null_params(br#"{"jsonrpc":"2.0","id":1,"result":{"a":{"params":null}}}"#),
            None
        );
        assert_eq!(
            without_null_params(b"{\"id\":1,\"method\":\"roots/list\",\"params\":null}\n")
                .as_deref(),
            Some(&b"{\"id\":1,\"method\":\"roots/list\"}\n"[..])
        );
        // A request the server sends while the probe is pending is not its answer.
        assert!(!is_probe_answer(
            br#"{"jsonrpc":"2.0","id":"tower-mcp.initialized","method":"roots/list"}"#
        ));
        assert!(!is_probe_answer(br#"{"jsonrpc":"2.0","id":1,"result":{}}"#));
    }

    #[tokio::test]
    async fn releases_on_the_matching_answer_even_when_split_across_writes() {
        let gate = Gate::default();
        *gate.waiting.lock().unwrap() = (Value::from(7), Vec::new());
        gate.armed.store(true, Ordering::Release);
        gate.saw_output(
            b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/message\",\"params\":{}}\n",
        );
        gate.saw_output(b"{\"jsonrpc\":\"2.0\",\"id\":8,\"result\":{}}\n");
        assert!(gate.armed.load(Ordering::Acquire));
        gate.saw_output(b"{\"jsonrpc\":\"2.0\",\"id\":7,");
        assert!(gate.armed.load(Ordering::Acquire));
        gate.saw_output(b"\"result\":{}}\n");
        assert!(!gate.armed.load(Ordering::Acquire));
        // The permit is stored, so the pump wakes even if it waits later.
        tokio::time::timeout(Duration::from_secs(1), gate.released.notified())
            .await
            .unwrap();
    }

    #[test]
    fn finds_the_id_of_any_request() {
        assert_eq!(
            request_id(br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{}}"#),
            Some((Value::from(1), false))
        );
        assert_eq!(
            request_id(br#"{"jsonrpc":"2.0","id":"a","method":"initialize"}"#),
            Some((Value::from("a"), true))
        );
        // Not requests: a notification, an answer, an id of no valid kind.
        assert_eq!(
            request_id(br#"{"jsonrpc":"2.0","method":"notifications/cancelled"}"#),
            None
        );
        assert_eq!(request_id(br#"{"jsonrpc":"2.0","id":1,"result":{}}"#), None);
        assert_eq!(
            request_id(br#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#),
            None
        );
    }

    #[tokio::test]
    async fn a_wait_ends_when_the_flag_is_cleared_and_not_on_a_stale_permit() {
        let gate = Arc::new(Gate::default());
        // A permit left by an earlier wait that ran into its bound.
        gate.released.notify_one();
        gate.armed.store(true, Ordering::Release);
        let waiter = Arc::clone(&gate);
        let wait = tokio::spawn(async move {
            let started = std::time::Instant::now();
            waiter.wait(&waiter.armed, Duration::from_secs(5)).await;
            started.elapsed()
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!wait.is_finished(), "the stale permit ended the wait");
        gate.release();
        let waited = wait.await.unwrap();
        assert!(waited < Duration::from_secs(2), "{waited:?}");
        // Released once: a second release leaves no permit behind.
        gate.release();
        assert!(
            tokio::time::timeout(Duration::from_millis(20), gate.released.notified())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_wait_is_bounded() {
        let gate = Gate::default();
        gate.armed.store(true, Ordering::Release);
        gate.wait(&gate.armed, Duration::from_millis(20)).await;
        assert!(!gate.armed.load(Ordering::Acquire));
    }
}
