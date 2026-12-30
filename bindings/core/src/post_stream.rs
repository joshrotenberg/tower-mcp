//! Request-scoped notifications on the POST response.
//!
//! On the session path of the engine's HTTP transport, what a handler reports
//! while it runs (`notifications/progress`, `notifications/message`) goes to
//! the session's notification channel, which only the standalone GET stream
//! drains: without one the messages are dropped, and the POST is answered as
//! plain JSON either way (see `bindings/ENGINE_PROPOSALS.md`). FastMCP and
//! the official SDKs relate those messages to the request and write them on
//! the POST's own SSE response, ahead of the result.
//!
//! This module gives the bindings that behaviour from outside the engine. A
//! middleware in front of the transport hands each POST that accepts
//! `text/event-stream` a [`PostStream`]; the engine bridges it into the
//! request context; [`crate::ctx`] sends progress and log messages to it. A
//! request whose handler reports nothing keeps the engine's response
//! untouched. The first message turns the response into SSE: the messages in
//! order, then whatever the engine answered.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::Response;
use futures::StreamExt;
use futures::future::{BoxFuture, Either};
use futures::task::AtomicWaker;
use serde_json::Value;
use tokio::sync::mpsc;

const PROTOCOL_VERSION_HEADER: &str = "mcp-protocol-version";

/// What a handler has reported and the POST has not written yet. Made for
/// every POST, so a call that reports nothing must pay next to nothing for
/// it: one allocation, and no lock (`reported` says whether to look).
#[derive(Default)]
struct Queue {
    state: Mutex<(VecDeque<String>, bool)>,
    /// Something was queued at some point.
    reported: AtomicBool,
    /// The POST, waiting for a report or for the engine's answer.
    waker: AtomicWaker,
}

/// Where a handler's request-scoped notifications go while its POST is open.
///
/// Unbounded on purpose: a handler reports from synchronous code, which
/// cannot wait for room, and the reference SDKs do not drop progress. What
/// can queue up is bounded by what one handler call reports.
#[derive(Clone)]
pub(crate) struct PostStream(Arc<Queue>);

impl PostStream {
    /// Queue one JSON-RPC notification. Returns it back when the POST is
    /// already answered, so the caller can fall back to the session stream.
    pub(crate) fn send(&self, method: &str, params: Value) -> Result<(), Value> {
        let mut state = self.0.state.lock().unwrap();
        if state.1 {
            return Err(params);
        }
        let frame = serde_json::json!({"jsonrpc": "2.0", "method": method, "params": params});
        state.0.push_back(frame.to_string());
        drop(state);
        self.0.reported.store(true, Ordering::SeqCst);
        self.0.waker.wake();
        Ok(())
    }

    /// Whether the POST can still take a notification.
    pub(crate) fn is_open(&self) -> bool {
        !self.0.state.lock().unwrap().1
    }
}

/// The POST's end of the queue. Dropping it closes the queue to handlers.
struct Reports(Arc<Queue>);

impl Reports {
    fn try_recv(&mut self) -> Option<String> {
        if !self.0.reported.load(Ordering::SeqCst) {
            return None;
        }
        self.0.state.lock().unwrap().0.pop_front()
    }

    /// The next report if there is one; else the task is woken by the next.
    fn poll_recv(&mut self, cx: &mut Context<'_>) -> Poll<String> {
        // Registered before the look, so a report in between is not missed.
        self.0.waker.register(cx.waker());
        match self.try_recv() {
            Some(message) => Poll::Ready(message),
            None => Poll::Pending,
        }
    }

    /// The next report; waits for as long as there is none.
    async fn recv(&mut self) -> String {
        std::future::poll_fn(|cx| self.poll_recv(cx)).await
    }
}

impl Drop for Reports {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().1 = true;
    }
}

/// Whether one `Accept` member is `text/event-stream` with a non-zero weight.
fn is_event_stream_range(range: &str) -> bool {
    let mut parts = range.split(';');
    if !parts
        .next()
        .is_some_and(|media| media.trim().eq_ignore_ascii_case("text/event-stream"))
    {
        return false;
    }
    !parts.any(|parameter| {
        parameter.split_once('=').is_some_and(|(name, weight)| {
            name.trim().eq_ignore_ascii_case("q")
                && weight
                    .trim()
                    .parse::<f32>()
                    .is_ok_and(|weight| weight == 0.0)
        })
    })
}

/// Whether the client asked for SSE by name (a wildcard does not count, as
/// for the engine's GET stream).
fn accepts_event_stream(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::ACCEPT)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(is_event_stream_range)
}

/// The middleware as a tower layer: see the module documentation.
#[derive(Clone)]
pub(crate) struct PostStreamLayer;

impl<S> tower_layer::Layer<S> for PostStreamLayer {
    type Service = PostStreamService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        PostStreamService { inner }
    }
}

#[derive(Clone)]
pub(crate) struct PostStreamService<S> {
    inner: S,
}

impl<S> tower_service::Service<Request> for PostStreamService<S>
where
    S: tower_service::Service<Request, Response = Response, Error = Infallible>,
    S::Future: Send + 'static,
{
    type Response = Response;
    type Error = Infallible;
    type Future = Either<S::Future, Answer>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, mut request: Request) -> Self::Future {
        if request.method() != Method::POST || !accepts_event_stream(request.headers()) {
            return Either::Left(self.inner.call(request));
        }
        let version = request.headers().get(PROTOCOL_VERSION_HEADER).cloned();
        let queue = Arc::new(Queue::default());
        request.extensions_mut().insert(PostStream(queue.clone()));
        let call: Call = Box::pin(self.inner.call(request));
        Either::Right(Answer(Some((call, Reports(queue), version))))
    }
}

type Call = BoxFuture<'static, Result<Response, Infallible>>;

/// The answer to one POST: the engine's own, unless the handler reports
/// something first; then a stream (see [`stream`]). Written by hand so that
/// the common call, which reports nothing, costs one poll of the engine's
/// future and one look at a flag.
pub(crate) struct Answer(Option<(Call, Reports, Option<HeaderValue>)>);

impl Future for Answer {
    type Output = Result<Response, Infallible>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let Some((call, rx, _)) = self.0.as_mut() else {
            panic!("polled after completion");
        };
        // The queue is looked at first, so a handler that reported anything
        // is answered with SSE even when it has already finished.
        let (first, answer) = match rx.poll_recv(cx) {
            Poll::Ready(first) => (first, None),
            Poll::Pending => {
                let Poll::Ready(Ok(response)) = call.as_mut().poll(cx) else {
                    return Poll::Pending;
                };
                match rx.try_recv() {
                    Some(first) => (first, Some(response)),
                    None => return Poll::Ready(Ok(response)),
                }
            }
        };
        let (call, rx, version) = self.0.take().expect("checked above");
        Poll::Ready(Ok(stream(first, rx, call, answer, version)))
    }
}

/// The SSE response that starts with the report `first`.
fn stream(
    first: String,
    rx: Reports,
    call: Call,
    answer: Option<Response>,
    version: Option<HeaderValue>,
) -> Response {
    let (out_tx, mut out_rx) = mpsc::channel::<Result<Bytes, Infallible>>(32);
    tokio::spawn(async move {
        // A client that goes away drops the call, as it does in the engine.
        tokio::select! {
            () = out_tx.closed() => {}
            () = pump(first, rx, call, answer, &out_tx) => {}
        }
    });
    let mut response = Response::new(Body::from_stream(futures::stream::poll_fn(move |cx| {
        out_rx.poll_recv(cx)
    })));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    // The engine's own header is not known until the handler finishes; a
    // client past `initialize` states the negotiated version itself.
    if let Some(version) = version {
        headers.insert(PROTOCOL_VERSION_HEADER, version);
    }
    response
}

fn event(data: &str) -> Bytes {
    let mut out = String::with_capacity(data.len() + 32);
    out.push_str("event: message\n");
    for line in data.split('\n') {
        out.push_str("data: ");
        out.push_str(line.trim_end_matches('\r'));
        out.push('\n');
    }
    out.push('\n');
    Bytes::from(out)
}

/// Write the notifications as they come, then the engine's answer.
async fn pump(
    first: String,
    mut rx: Reports,
    mut call: Call,
    answer: Option<Response>,
    out: &mpsc::Sender<Result<Bytes, Infallible>>,
) {
    macro_rules! write {
        ($bytes:expr) => {
            if out.send(Ok($bytes)).await.is_err() {
                return;
            }
        };
    }
    write!(event(&first));
    let answer = match answer {
        Some(answer) => answer,
        None => {
            let mut keepalive = tokio::time::interval(Duration::from_secs(30));
            keepalive.tick().await;
            loop {
                tokio::select! {
                    biased;
                    message = rx.recv() => write!(event(&message)),
                    Ok(answer) = &mut call => break answer,
                    _ = keepalive.tick() => write!(Bytes::from_static(b": ping\n\n")),
                }
            }
        }
    };
    drop(call);
    while let Some(message) = rx.try_recv() {
        write!(event(&message));
    }
    let (parts, body) = answer.into_parts();
    let streamed = parts
        .headers
        .get(header::CONTENT_TYPE)
        .is_some_and(|kind| kind.as_bytes().starts_with(b"text/event-stream"));
    if streamed {
        // The engine turned the POST into a stream of its own (a sampling or
        // elicitation request to the client): pass its events through, with
        // what the handler reports meanwhile in between. The engine writes
        // one event per frame, so a frame boundary is an event boundary.
        let mut frames = body.into_data_stream();
        loop {
            tokio::select! {
                biased;
                message = rx.recv() => write!(event(&message)),
                frame = frames.next() => match frame {
                    Some(Ok(frame)) => write!(frame),
                    _ => break,
                },
            }
        }
        while let Some(message) = rx.try_recv() {
            write!(event(&message));
        }
        return;
    }
    // The status line is gone: like the engine after it has committed a
    // stream, an error answer travels in-band.
    match axum::body::to_bytes(body, usize::MAX).await {
        Ok(bytes) if !bytes.is_empty() => match std::str::from_utf8(&bytes) {
            Ok(text) => write!(event(text.trim_end())),
            Err(_) => tracing::warn!("POST answer is not UTF-8; dropped from the SSE response"),
        },
        Ok(_) => {
            if parts.status != StatusCode::ACCEPTED {
                tracing::debug!(status = %parts.status, "POST answered without a body");
            }
        }
        Err(error) => tracing::warn!(%error, "could not read the POST answer"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accepts(value: &str) -> bool {
        let mut headers = HeaderMap::new();
        headers.insert(header::ACCEPT, HeaderValue::from_str(value).unwrap());
        accepts_event_stream(&headers)
    }

    #[test]
    fn accept_header() {
        assert!(accepts("application/json, text/event-stream"));
        assert!(accepts("Text/Event-Stream;q=0.5"));
        assert!(!accepts("application/json"));
        assert!(!accepts("*/*"));
        assert!(!accepts("application/json, text/event-stream;q=0"));
        assert!(!accepts("text/event-stream; q=0.000"));
    }

    #[test]
    fn event_framing() {
        assert_eq!(&event("{}")[..], b"event: message\ndata: {}\n\n");
        assert_eq!(
            &event("a\r\nb")[..],
            b"event: message\ndata: a\ndata: b\n\n"
        );
    }
}
