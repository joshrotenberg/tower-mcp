//! Progress numbers as a JavaScript server writes them.
//!
//! The engine's `notifications/progress` carries `progress` and `total` as
//! `f64`, so a whole value leaves as `5.0`. A server on the TypeScript SDK
//! writes `5`: JavaScript has one number type and `JSON.stringify` gives a
//! whole number no fraction. On the POST response of a call the bindings
//! write the notification themselves (see [`crate::post_stream`]); on the
//! engine's own paths (stdio, a session's GET stream, a 2026-07-28 response)
//! the number is put right here, in the serialized message, on the way out:
//! [`rewrite`] under the stdio writer, [`Layer`] over HTTP.
//!
//! Installed only for a spec with `jsNumbers`; a message that is not a
//! progress notification is passed on untouched after one substring search.

use std::convert::Infallible;
use std::task::{Context, Poll};

use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::http::header;
use axum::response::Response;
use futures::StreamExt;
use futures::future::{FutureExt, Map};
use serde_json::{Number, Value};

/// The method as the engine serializes it.
const NEEDLE: &[u8] = br#""method":"notifications/progress""#;

/// The largest magnitude below which every whole `f64` is an exact integer.
const SAFE: f64 = 9_007_199_254_740_992.0;

fn whole(number: &mut Value) -> bool {
    let Some(value) = number
        .as_number()
        .filter(|n| n.is_f64())
        .and_then(Number::as_f64)
    else {
        return false;
    };
    if value.fract() != 0.0 || value.abs() >= SAFE {
        return false;
    }
    *number = Value::from(value as i64);
    true
}

/// One serialized JSON-RPC message with the whole numbers of a progress
/// notification written without a fraction, or `None` when there is nothing
/// to change: the common case, decided without parsing.
pub(crate) fn rewrite(message: &[u8]) -> Option<Vec<u8>> {
    memchr::memmem::find(message, NEEDLE)?;
    // A writer in front of this one may hand the line over with its newline.
    let (body, end): (&[u8], &[u8]) = match message.strip_suffix(b"\n") {
        Some(body) => (body, b"\n"),
        None => (message, b""),
    };
    let mut value: Value = serde_json::from_slice(body).ok()?;
    if value.get("method").and_then(Value::as_str) != Some("notifications/progress") {
        return None;
    }
    let params = value.get_mut("params")?.as_object_mut()?;
    let mut changed = false;
    for key in ["progress", "total"] {
        if let Some(number) = params.get_mut(key) {
            changed |= whole(number);
        }
    }
    if !changed {
        return None;
    }
    let mut out = serde_json::to_vec(&value).ok()?;
    out.extend_from_slice(end);
    Some(out)
}

/// [`rewrite`] for one server-sent event: its `data:` lines.
fn rewrite_event(frame: &[u8]) -> Option<Vec<u8>> {
    memchr::memmem::find(frame, NEEDLE)?;
    let mut out = Vec::with_capacity(frame.len());
    let mut changed = false;
    for line in frame.split_inclusive(|byte| *byte == b'\n') {
        let rewritten = line.strip_prefix(b"data:").and_then(|data| {
            let data = data.strip_prefix(b" ").unwrap_or(data);
            rewrite(data)
        });
        match rewritten {
            Some(data) => {
                changed = true;
                out.extend_from_slice(b"data: ");
                out.extend_from_slice(&data);
            }
            None => out.extend_from_slice(line),
        }
    }
    changed.then_some(out)
}

/// The HTTP side: [`rewrite`] on every event of a stream the engine answers
/// with. A response that is not a stream is handed on as it is.
#[derive(Clone)]
pub(crate) struct Layer;

impl<S> tower_layer::Layer<S> for Layer {
    type Service = Service<S>;

    fn layer(&self, inner: S) -> Self::Service {
        Service { inner }
    }
}

#[derive(Clone)]
pub(crate) struct Service<S> {
    inner: S,
}

type Answer = Result<Response, Infallible>;

fn streams(answer: Answer) -> Answer {
    let Ok(response) = answer;
    let streamed = response
        .headers()
        .get(header::CONTENT_TYPE)
        .is_some_and(|kind| kind.as_bytes().starts_with(b"text/event-stream"));
    if !streamed {
        return Ok(response);
    }
    let (parts, body) = response.into_parts();
    // The engine writes one event per frame, so a frame holds a whole message.
    let frames = body.into_data_stream().map(|frame| {
        frame.map(|frame| match rewrite_event(&frame) {
            Some(rewritten) => Bytes::from(rewritten),
            None => frame,
        })
    });
    Ok(Response::from_parts(parts, Body::from_stream(frames)))
}

impl<S> tower_service::Service<Request> for Service<S>
where
    S: tower_service::Service<Request, Response = Response, Error = Infallible>,
{
    type Response = Response;
    type Error = Infallible;
    type Future = Map<S::Future, fn(Answer) -> Answer>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, request: Request) -> Self::Future {
        self.inner
            .call(request)
            .map(streams as fn(Answer) -> Answer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(bytes: Option<Vec<u8>>) -> Option<String> {
        bytes.map(|bytes| String::from_utf8(bytes).unwrap())
    }

    #[test]
    fn whole_numbers_lose_the_fraction_and_nothing_else_changes() {
        // What the engine writes for `report_progress(5.0, Some(10.0), ..)`.
        let wire = serde_json::to_string(&serde_json::json!({
            "jsonrpc": "2.0", "method": "notifications/progress",
            "params": { "progressToken": "t", "progress": 5.0, "total": 10.0, "message": "half 5.0" }
        }))
        .unwrap();
        assert!(wire.contains(r#""progress":5.0"#));
        assert_eq!(
            text(rewrite(wire.as_bytes())).unwrap(),
            r#"{"jsonrpc":"2.0","method":"notifications/progress","params":{"progressToken":"t","progress":5,"total":10,"message":"half 5.0"}}"#
        );
        let line = format!("{wire}\n");
        assert!(text(rewrite(line.as_bytes())).unwrap().ends_with("\"}}\n"));
    }

    #[test]
    fn fractions_and_other_messages_are_left_alone() {
        let fraction = br#"{"jsonrpc":"2.0","method":"notifications/progress","params":{"progressToken":1,"progress":0.5}}"#;
        assert_eq!(rewrite(fraction), None);
        let mixed = br#"{"jsonrpc":"2.0","method":"notifications/progress","params":{"progressToken":1.0,"progress":2.5,"total":5.0}}"#;
        assert_eq!(
            text(rewrite(mixed)).unwrap(),
            r#"{"jsonrpc":"2.0","method":"notifications/progress","params":{"progressToken":1.0,"progress":2.5,"total":5}}"#
        );
        assert_eq!(
            rewrite(br#"{"jsonrpc":"2.0","id":1,"result":{"progress":5.0}}"#),
            None
        );
        // The method as text inside a result: quoted there, so no match; and
        // as a member somewhere else: not this message's method.
        let inside = serde_json::to_vec(&serde_json::json!({
            "jsonrpc": "2.0", "id": 1,
            "result": { "structuredContent": { "method": "notifications/progress", "params": { "progress": 1.0 } } }
        }))
        .unwrap();
        assert_eq!(rewrite(&inside), None);
        // Too large to be an exact integer: as the engine wrote it.
        let huge = br#"{"jsonrpc":"2.0","method":"notifications/progress","params":{"progressToken":1,"progress":1e300}}"#;
        assert_eq!(rewrite(huge), None);
    }

    #[test]
    fn events_are_rewritten_by_data_line() {
        let frame = b"id: 3\nevent: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\",\"params\":{\"progressToken\":\"t\",\"progress\":1.0,\"total\":3.0}}\n\n";
        assert_eq!(
            text(rewrite_event(frame)).unwrap(),
            "id: 3\nevent: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\",\"params\":{\"progressToken\":\"t\",\"progress\":1,\"total\":3}}\n\n"
        );
        assert_eq!(rewrite_event(b"event: message\ndata: {}\n\n"), None);
    }
}
