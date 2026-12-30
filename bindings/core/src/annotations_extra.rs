//! Tool annotations the engine has no field for.
//!
//! The engine's `ToolAnnotations` is a closed struct, so a member it does not
//! know (`category`, `conditions`, ...) is dropped when a tool definition
//! becomes typed (see `bindings/ENGINE_PROPOSALS.md`). The SDKs list whatever
//! the server declared. Nothing typed can carry such members through the
//! engine except a definition's `_meta`, so they travel there:
//!
//! - [`stash`] (a `tools/list` result the language side answered whole) and
//!   [`mark`] (a tool registered with `annotationsExtra`) put them into the
//!   definition's `_meta` under [`KEY`], inside the router, where
//!   [`CompatLayer`](crate::compat::CompatLayer) sees the result;
//! - [`restore`] moves them back into `annotations` in the serialized
//!   message, on the way out: [`Writer`] over stdio, [`middleware`] over HTTP.
//!
//! All of it is installed only for a spec that [`wanted`] it; a message
//! without the key is passed on untouched after one substring search.

use std::pin::Pin;
use std::task::{Context, Poll, ready};

use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::http::{HeaderValue, Method, header};
use axum::middleware::Next;
use axum::response::Response;
use futures::StreamExt;
use serde_json::{Map, Value, json};
use tokio::io::AsyncWrite;
use tower_mcp::protocol::ToolDefinition;

use crate::spec::ServerSpec;

/// Key in a tool definition's `_meta` that holds the members on their way out.
pub(crate) const KEY: &str = "io.tower-mcp/annotationsExtra";

/// The key as it stands in a serialized message. Inside a JSON string the
/// quotes would be escaped, so only a real member matches.
const NEEDLE: &[u8] = br#""io.tower-mcp/annotationsExtra":"#;

/// The members of `ToolAnnotations` the engine carries itself.
const TYPED: [&str; 5] = [
    "title",
    "readOnlyHint",
    "destructiveHint",
    "idempotentHint",
    "openWorldHint",
];

/// Whether `spec` can list a tool with such members: it names some, or the
/// language side answers `tools/list` itself with a result that becomes
/// typed (a `verbatim` one never does, so it loses nothing).
pub(crate) fn wanted(spec: &ServerSpec) -> bool {
    spec.tools.iter().any(|tool| {
        tool.annotations_extra
            .as_ref()
            .is_some_and(|m| !m.is_empty())
    }) || spec
        .raw_methods
        .as_ref()
        .is_some_and(|raw| !raw.verbatim && raw.methods.iter().any(|method| method == "tools/list"))
}

fn marker(members: Map<String, Value>, bare: bool) -> Value {
    // `bare`: the definition had no `_meta` of its own.
    json!({ "members": members, "bare": bare })
}

/// Put `members` into the `_meta` of a typed definition.
pub(crate) fn mark(tool: &mut ToolDefinition, members: &Map<String, Value>) {
    let bare = tool.meta.is_none();
    if let Some(meta) = tool
        .meta
        .get_or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
    {
        meta.insert(KEY.to_owned(), marker(members.clone(), bare));
    }
}

/// In a `tools/list` result as the language side wrote it, move every
/// annotation member the engine would drop into the definition's `_meta`.
pub(crate) fn stash(result: &mut Value) {
    let Some(tools) = result.get_mut("tools").and_then(Value::as_array_mut) else {
        return;
    };
    for tool in tools {
        let Some(tool) = tool.as_object_mut() else {
            continue;
        };
        let Some(annotations) = tool.get_mut("annotations").and_then(Value::as_object_mut) else {
            continue;
        };
        if annotations.keys().all(|key| TYPED.contains(&key.as_str())) {
            continue;
        }
        let mut members = Map::new();
        let keys: Vec<String> = annotations
            .keys()
            .filter(|key| !TYPED.contains(&key.as_str()))
            .cloned()
            .collect();
        for key in keys {
            if let Some(value) = annotations.shift_remove(&key) {
                members.insert(key, value);
            }
        }
        match tool.get_mut("_meta") {
            Some(Value::Object(meta)) => {
                meta.insert(KEY.to_owned(), marker(members, false));
            }
            // Anything else is not a `_meta` the engine accepts: no answer
            // will be written, so there is nothing to carry.
            Some(other) if !other.is_null() => {}
            _ => {
                tool.insert("_meta".to_owned(), json!({ KEY: marker(members, true) }));
            }
        }
    }
}

fn restore_message(message: &mut Value) -> bool {
    let Some(tools) = message
        .pointer_mut("/result/tools")
        .and_then(Value::as_array_mut)
    else {
        return false;
    };
    let mut changed = false;
    for tool in tools {
        let Some(tool) = tool.as_object_mut() else {
            continue;
        };
        let Some(meta) = tool.get_mut("_meta").and_then(Value::as_object_mut) else {
            continue;
        };
        let Some(mut marker) = meta.shift_remove(KEY) else {
            continue;
        };
        changed = true;
        if meta.is_empty() && marker["bare"] == true {
            tool.shift_remove("_meta");
        }
        let Value::Object(members) = marker["members"].take() else {
            continue;
        };
        match tool.get_mut("annotations").and_then(Value::as_object_mut) {
            Some(annotations) => annotations.extend(members),
            None => {
                tool.insert("annotations".to_owned(), Value::Object(members));
            }
        }
    }
    changed
}

/// One serialized JSON-RPC message (or batch) with the members back in
/// `annotations`, or `None` when it carries none: the common case, decided
/// without parsing.
pub(crate) fn restore(message: &[u8]) -> Option<Vec<u8>> {
    memchr::memmem::find(message, NEEDLE)?;
    let mut value: Value = serde_json::from_slice(message).ok()?;
    let changed = match &mut value {
        Value::Array(batch) => batch
            .iter_mut()
            .fold(false, |changed, message| restore_message(message) | changed),
        message => restore_message(message),
    };
    if !changed {
        return None;
    }
    serde_json::to_vec(&value).ok()
}

/// [`restore`] for one server-sent event: its `data:` lines.
fn restore_event(frame: &[u8]) -> Option<Vec<u8>> {
    memchr::memmem::find(frame, NEEDLE)?;
    let mut out = Vec::with_capacity(frame.len());
    let mut changed = false;
    for line in frame.split_inclusive(|byte| *byte == b'\n') {
        let restored = line.strip_prefix(b"data:").and_then(|data| {
            let data = data.strip_prefix(b" ").unwrap_or(data);
            let (data, end) = match data.strip_suffix(b"\n") {
                Some(data) => (data, &b"\n"[..]),
                None => (data, &b""[..]),
            };
            restore(data).map(|restored| [&restored[..], end].concat())
        });
        match restored {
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

/// The stdio output with [`restore`] applied to every message. The engine
/// hands a message over in one write and the line break in another (the
/// handshake gate underneath relies on the same), so a write is a message.
/// With `enabled` false it only hands on what it is given.
pub(crate) struct Writer<W> {
    inner: W,
    /// What is done to a message; `None` hands on what it is given.
    rewrite: Option<Rewrite>,
    /// A restored message `inner` has not taken whole yet.
    out: Vec<u8>,
}

/// A message as it should be written, or `None` to write it as it is.
pub(crate) type Rewrite = fn(&[u8]) -> Option<Vec<u8>>;

impl<W> Writer<W> {
    pub(crate) fn new(inner: W, enabled: bool) -> Self {
        Self::with(inner, enabled.then_some(restore as Rewrite))
    }

    /// The same writer for another rewrite of whole messages.
    pub(crate) fn with(inner: W, rewrite: Option<Rewrite>) -> Self {
        Self {
            inner,
            rewrite,
            out: Vec::new(),
        }
    }
}

impl<W: AsyncWrite + Unpin> Writer<W> {
    fn poll_drain(&mut self, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        while !self.out.is_empty() {
            let written = ready!(Pin::new(&mut self.inner).poll_write(cx, &self.out))?;
            if written == 0 {
                return Poll::Ready(Err(std::io::ErrorKind::WriteZero.into()));
            }
            self.out.drain(..written);
        }
        Poll::Ready(Ok(()))
    }
}

impl<W: AsyncWrite + Unpin> AsyncWrite for Writer<W> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let this = &mut *self;
        let Some(rewrite) = this.rewrite else {
            return Pin::new(&mut this.inner).poll_write(cx, buf);
        };
        ready!(this.poll_drain(cx))?;
        let Some(restored) = rewrite(buf) else {
            return Pin::new(&mut this.inner).poll_write(cx, buf);
        };
        // The message is taken whole; what `inner` does not take at once
        // goes out ahead of the next write, or with the flush.
        this.out = restored;
        if let Poll::Ready(Err(error)) = this.poll_drain(cx) {
            return Poll::Ready(Err(error));
        }
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        ready!(self.poll_drain(cx))?;
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        ready!(self.poll_drain(cx))?;
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// The HTTP side: [`restore`] on the answer to a POST, a JSON body or the
/// events of a stream. It sits next to the transport, inside whatever else
/// rewrites the response.
pub(crate) async fn middleware(request: Request, next: Next) -> Response {
    if request.method() != Method::POST {
        return next.run(request).await;
    }
    let (mut parts, body) = next.run(request).await.into_parts();
    let kind = parts
        .headers
        .get(header::CONTENT_TYPE)
        .map(|kind| kind.as_bytes().to_ascii_lowercase())
        .unwrap_or_default();
    if kind.starts_with(b"application/json") {
        let bytes = match axum::body::to_bytes(body, usize::MAX).await {
            Ok(bytes) => bytes,
            Err(error) => {
                tracing::warn!(%error, "could not read the POST answer");
                parts.status = axum::http::StatusCode::INTERNAL_SERVER_ERROR;
                parts.headers.remove(header::CONTENT_LENGTH);
                return Response::from_parts(parts, Body::empty());
            }
        };
        let bytes = match restore(&bytes) {
            Some(restored) => {
                if parts.headers.contains_key(header::CONTENT_LENGTH) {
                    parts
                        .headers
                        .insert(header::CONTENT_LENGTH, HeaderValue::from(restored.len()));
                }
                Bytes::from(restored)
            }
            None => bytes,
        };
        return Response::from_parts(parts, Body::from(bytes));
    }
    if kind.starts_with(b"text/event-stream") {
        // The engine writes one event per frame, so a frame holds a whole
        // message.
        let frames = body.into_data_stream().map(|frame| {
            frame.map(|frame| match restore_event(&frame) {
                Some(restored) => Bytes::from(restored),
                None => frame,
            })
        });
        return Response::from_parts(parts, Body::from_stream(frames));
    }
    Response::from_parts(parts, body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    fn listed() -> Value {
        let mut result = json!({ "tools": [
            { "name": "click", "inputSchema": { "type": "object" },
              "annotations": { "category": "input", "readOnlyHint": false, "conditions": ["a", "b"] } },
            { "name": "plain", "inputSchema": { "type": "object" },
              "annotations": { "title": "Plain", "readOnlyHint": true } },
            { "name": "meta", "inputSchema": { "type": "object" },
              "annotations": { "category": "debugging" }, "_meta": { "mine": 1 } },
            { "name": "none", "inputSchema": { "type": "object" } },
        ], "nextCursor": "2" });
        stash(&mut result);
        result
    }

    #[test]
    fn members_survive_the_typed_result() {
        let stashed = listed();
        assert_eq!(
            stashed["tools"][0]["annotations"],
            json!({ "readOnlyHint": false })
        );
        assert!(stashed["tools"][1].get("_meta").is_none());
        // What the engine does with the result: typed, then written.
        let typed: tower_mcp::protocol::ListToolsResult = serde_json::from_value(stashed).unwrap();
        let wire =
            serde_json::to_vec(&json!({ "jsonrpc": "2.0", "id": 7, "result": typed })).unwrap();
        let restored: Value = serde_json::from_slice(&restore(&wire).unwrap()).unwrap();
        assert_eq!(
            restored,
            json!({ "jsonrpc": "2.0", "id": 7, "result": { "tools": [
                { "name": "click", "inputSchema": { "type": "object" },
                  "annotations": { "readOnlyHint": false, "category": "input", "conditions": ["a", "b"] } },
                { "name": "plain", "inputSchema": { "type": "object" },
                  "annotations": { "title": "Plain", "readOnlyHint": true } },
                { "name": "meta", "inputSchema": { "type": "object" },
                  "annotations": { "category": "debugging" }, "_meta": { "mine": 1 } },
                { "name": "none", "inputSchema": { "type": "object" } },
            ], "nextCursor": "2" } })
        );
    }

    #[test]
    fn a_registered_tool_is_marked() {
        let mut tool: ToolDefinition =
            serde_json::from_value(json!({ "name": "t", "inputSchema": { "type": "object" } }))
                .unwrap();
        let members = json!({ "category": "x" });
        mark(&mut tool, members.as_object().unwrap());
        let wire = serde_json::to_vec(&json!({ "id": 1, "result": { "tools": [tool] } })).unwrap();
        let restored: Value = serde_json::from_slice(&restore(&wire).unwrap()).unwrap();
        assert_eq!(
            restored["result"]["tools"][0],
            json!({ "name": "t", "inputSchema": { "type": "object" }, "annotations": { "category": "x" } })
        );
    }

    #[test]
    fn other_messages_are_left_alone() {
        assert!(restore(br#"{"jsonrpc":"2.0","id":1,"result":{"tools":[]}}"#).is_none());
        // The key as text, in a tool result: quoted, so not a member.
        let text = json!({ "id": 1, "result": { "content": [
            { "type": "text", "text": format!("{{\"{KEY}\":{{}}}}") }
        ] } });
        assert!(restore(&serde_json::to_vec(&text).unwrap()).is_none());
        // The key as a member somewhere else.
        let elsewhere = json!({ "id": 1, "result": { "structuredContent": { KEY: {} } } });
        assert!(restore(&serde_json::to_vec(&elsewhere).unwrap()).is_none());
    }

    #[test]
    fn events_are_restored_by_data_line() {
        let typed: tower_mcp::protocol::ListToolsResult = serde_json::from_value(listed()).unwrap();
        let wire = serde_json::to_string(&json!({ "id": 1, "result": typed })).unwrap();
        let frame = format!("id: 4\nevent: message\ndata: {wire}\n\n");
        let restored = String::from_utf8(restore_event(frame.as_bytes()).unwrap()).unwrap();
        assert!(restored.starts_with("id: 4\nevent: message\ndata: {"));
        assert!(restored.ends_with("}\n\n"));
        assert!(!restored.contains(KEY));
        assert!(restored.contains(r#""category":"input""#));
        assert!(restore_event(b"event: message\ndata: {}\n\n").is_none());
    }

    /// A writer that takes a few bytes a call, and remembers the calls.
    struct Trickle(Vec<Vec<u8>>, usize);

    impl AsyncWrite for Trickle {
        fn poll_write(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            let taken = buf.len().min(self.1);
            self.0.push(buf[..taken].to_vec());
            Poll::Ready(Ok(taken))
        }

        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn the_writer_restores_a_message_and_hands_on_the_rest_as_written() {
        let typed: tower_mcp::protocol::ListToolsResult = serde_json::from_value(listed()).unwrap();
        let wire = serde_json::to_string(&json!({ "id": 1, "result": typed })).unwrap();
        let plain = r#"{"id":0,"result":{}}"#;
        for step in [3, 1 << 20] {
            let mut writer = Writer::new(Trickle(Vec::new(), step), true);
            // As the engine writes: the message, then the line break.
            for message in [plain, &wire, plain] {
                writer.write_all(message.as_bytes()).await.unwrap();
                writer.write_all(b"\n").await.unwrap();
                writer.flush().await.unwrap();
            }
            let output = String::from_utf8(writer.inner.0.concat()).unwrap();
            let lines: Vec<&str> = output.lines().collect();
            assert_eq!(lines.len(), 3, "step {step}");
            assert_eq!((lines[0], lines[2]), (plain, plain));
            assert!(!lines[1].contains(KEY));
            let listed: Value = serde_json::from_str(lines[1]).unwrap();
            assert_eq!(
                listed["result"]["tools"][0]["annotations"]["conditions"],
                json!(["a", "b"])
            );
            if step > wire.len() {
                // Nothing is cut up or joined: the gate underneath looks at
                // how each write ends.
                assert_eq!(writer.inner.0.len(), 6);
                assert_eq!(writer.inner.0[0], plain.as_bytes());
                assert_eq!(writer.inner.0[1], b"\n");
            }
        }
        let mut off = Writer::new(Vec::new(), false);
        off.write_all(wire.as_bytes()).await.unwrap();
        assert_eq!(off.inner, wire.as_bytes());
    }
}
