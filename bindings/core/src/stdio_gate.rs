//! A handshake barrier for the engine's two-way stdio transport.
//!
//! `BidirectionalStdioTransport` dispatches every request on its own task as
//! it is read, so a request written right behind `initialize` can overtake it
//! and be refused as "not initialized" (see `bindings/ENGINE_PROPOSALS.md`).
//! The plain `StdioTransport` waits for the handshake. This gives the two-way
//! transport the same guarantee from outside: input passes through a pipe
//! that stops after an `initialize` request until the answer to it has been
//! written to stdout.

use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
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
}

impl Gate {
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
                self.armed.store(false, Ordering::Release);
                self.released.notify_one();
                return;
            }
        }
    }
}

/// The id of `line` if it is an `initialize` request.
fn initialize_id(line: &[u8]) -> Option<Value> {
    #[derive(serde::Deserialize)]
    struct Peek<'a> {
        #[serde(borrow, default)]
        method: Option<std::borrow::Cow<'a, str>>,
        #[serde(default)]
        id: Option<Value>,
    }
    let peek: Peek = serde_json::from_slice(line).ok()?;
    (peek.method.as_deref() == Some("initialize")).then_some(())?;
    peek.id
}

/// Stdout, watched for the answer the gate waits for.
pub(crate) struct GateWriter {
    inner: tokio::io::Stdout,
    gate: Arc<Gate>,
}

impl AsyncWrite for GateWriter {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let written = ready!(Pin::new(&mut self.inner).poll_write(cx, buf))?;
        if self.gate.armed.load(Ordering::Acquire) {
            self.gate.saw_output(&buf[..written]);
        }
        Poll::Ready(Ok(written))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Stdin behind the gate, and stdout watched by it. Must be called inside a
/// tokio runtime; the pump task ends when stdin does or the reader is dropped.
pub(crate) fn streams() -> (DuplexStream, GateWriter) {
    let gate = Arc::new(Gate::default());
    let (mut tx, rx) = tokio::io::duplex(64 * 1024);
    let pump = Arc::clone(&gate);
    tokio::spawn(async move {
        let mut stdin = BufReader::new(tokio::io::stdin());
        let mut line = Vec::new();
        loop {
            line.clear();
            match stdin.read_until(b'\n', &mut line).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let id = initialize_id(&line);
            if let Some(id) = &id {
                *pump.waiting.lock().unwrap() = (id.clone(), Vec::new());
                pump.armed.store(true, Ordering::Release);
            }
            if tx.write_all(&line).await.is_err() {
                break;
            }
            if id.is_some() {
                // Bounded: a transport that never answers must not wedge
                // the connection for good.
                let _ =
                    tokio::time::timeout(Duration::from_secs(30), pump.released.notified()).await;
                pump.armed.store(false, Ordering::Release);
            }
        }
        // Dropping `tx` is the end of input for the transport.
    });
    (
        rx,
        GateWriter {
            inner: tokio::io::stdout(),
            gate,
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
}
