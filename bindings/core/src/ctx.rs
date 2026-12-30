//! Context operations by name.
//!
//! Both bindings expose the request context to handlers through this one
//! function, so `ctx.progress(...)`, `ctx.sample(...)` and the rest behave the
//! same in Python and in Node. Arguments and results are JSON in wire shape.

use serde_json::{Number, Value, json};
use tower_mcp::RequestContext;
use tower_mcp::context::{ServerNotification, notification_channel};
use tower_mcp::protocol::{LogLevel, LoggingMessageParams};

use crate::Failure;
use crate::post_stream::PostStream;

#[derive(Clone)]
struct SessionKey(String);

static NEXT_SESSION_KEY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn rpc(error: tower_mcp::Error) -> Failure {
    match error {
        tower_mcp::Error::JsonRpc(e) => Failure::Rpc {
            code: e.code,
            message: e.message,
            data: e.data,
        },
        other => Failure::Raised(other.to_string()),
    }
}

fn invalid(what: impl std::fmt::Display) -> Failure {
    Failure::Rpc {
        code: -32602,
        message: what.to_string(),
        data: None,
    }
}

/// The POST response this request can still write notifications to, if the
/// bindings relate them to it (see [`crate::post_stream`]). A 2026-07-28
/// request has none: there the engine streams on the POST itself.
fn post_stream(ctx: &RequestContext) -> Option<&PostStream> {
    if ctx.per_request_meta().is_some_and(|meta| {
        meta.protocol_version.as_deref() == Some(tower_mcp::protocol::PROTOCOL_VERSION_2026_07_28)
    }) {
        return None;
    }
    ctx.extension::<PostStream>()
}

/// Whether what this request reports now is written on its own POST
/// response. There the reports and the answer leave in the order they were
/// made; on the engine's own paths (stdio, the GET stream, 2026-07-28) a
/// report and an answer given right after it can change places.
pub fn reports_on_post(ctx: &RequestContext) -> bool {
    post_stream(ctx).is_some_and(PostStream::is_open)
}

/// Whether a progress report made now cannot be overtaken by the answer:
/// it goes on the POST response, or nowhere (no progress token).
pub fn progress_in_order(ctx: &RequestContext) -> bool {
    ctx.progress_token().is_none() || reports_on_post(ctx)
}

/// Send `notifications/progress` for this request; a no-op when the client
/// sent no progress token.
///
/// `progress` and `total` are written as given when the notification goes on
/// the POST response, so a binding decides whether `1` or `1.0` is sent. On
/// the engine's own paths (stdio, the GET stream, 2026-07-28) they are `f64`.
pub fn progress(
    ctx: &RequestContext,
    progress: Number,
    total: Option<Number>,
    message: Option<&str>,
) {
    if let (Some(token), Some(stream)) = (ctx.progress_token(), post_stream(ctx)) {
        let mut params = serde_json::Map::new();
        params.insert(
            "progressToken".into(),
            serde_json::to_value(token).unwrap_or(Value::Null),
        );
        params.insert("progress".into(), Value::Number(progress.clone()));
        if let Some(total) = &total {
            params.insert("total".into(), Value::Number(total.clone()));
        }
        if let Some(message) = message {
            params.insert("message".into(), message.into());
        }
        if stream
            .send("notifications/progress", Value::Object(params))
            .is_ok()
        {
            return;
        }
    }
    ctx.report_progress_sync(
        progress.as_f64().unwrap_or(0.0),
        total.as_ref().and_then(Number::as_f64),
        message,
    );
}

/// Send `notifications/message` for this request, subject to the level the
/// client set with `logging/setLevel`.
pub fn log(ctx: &RequestContext, params: LoggingMessageParams) {
    let Some(stream) = post_stream(ctx) else {
        return ctx.send_log(params);
    };
    // The level filter is the engine's: the message goes through a copy of
    // the context that hands it back instead of to the session.
    let (tx, mut rx) = notification_channel(1);
    ctx.clone().with_notification_sender(tx).send_log(params);
    if let Ok(ServerNotification::LogMessage(params)) = rx.try_recv() {
        let wire = serde_json::to_value(&params).unwrap_or(Value::Null);
        if stream.send("notifications/message", wire).is_err() {
            // The POST is answered already (a handler's background work).
            ctx.send_log(params);
        }
    }
}

/// Operations that never wait: safe to call while holding an interpreter lock.
///
/// Returns `None` when `op` is not a synchronous operation.
pub fn ctx_op_sync(ctx: &RequestContext, op: &str, args: &Value) -> Option<Result<Value, Failure>> {
    Some(Ok(match op {
        "is_cancelled" => json!(ctx.is_cancelled()),
        "request_id" => serde_json::to_value(ctx.request_id()).unwrap_or(Value::Null),
        "progress_token" => serde_json::to_value(ctx.progress_token()).unwrap_or(Value::Null),
        "request_meta" => ctx
            .request_meta()
            .map(|m| Value::Object(m.clone()))
            .unwrap_or(Value::Null),
        "client_info" => serde_json::to_value(ctx.client_info()).unwrap_or(Value::Null),
        "input_responses" => serde_json::to_value(ctx.input_responses()).unwrap_or(Value::Null),
        "request_state" => json!(ctx.request_state()),
        "per_request_meta" => serde_json::to_value(ctx.per_request_meta()).unwrap_or(Value::Null),
        "client_capabilities" => ctx
            .per_request_meta()
            .and_then(|meta| meta.client_capabilities.clone())
            .or_else(|| ctx.session().and_then(|session| session.get()))
            .and_then(|caps: tower_mcp::ClientCapabilities| serde_json::to_value(caps).ok())
            .unwrap_or(Value::Null),
        // Who the engine authenticated (`http.auth`): `{subject, client_id,
        // scopes, claims, token_type}`, or null without authentication.
        "auth" => crate::auth::identity(ctx),
        // A stable identifier for the session this request belongs to, made
        // on first use; null when the transport has no session.
        "session_key" => match ctx.session() {
            Some(session) => {
                let key = session.get::<SessionKey>().unwrap_or_else(|| {
                    let key = SessionKey(format!(
                        "{:016x}",
                        NEXT_SESSION_KEY.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                    ));
                    session.insert(key.clone());
                    key
                });
                json!(key.0)
            }
            None => Value::Null,
        },
        "can_sample" => json!(ctx.can_sample()),
        "can_elicit" => json!(ctx.can_elicit()),
        "encode_state" => {
            let Some(codec) = ctx.request_state_codec() else {
                return Some(Err(Failure::Raised(
                    "no request-state key is configured on the server".into(),
                )));
            };
            match codec.encode(args) {
                Ok(token) => json!(token),
                Err(e) => return Some(Err(Failure::Raised(e.to_string()))),
            }
        }
        "decode_state" => {
            let Some(codec) = ctx.request_state_codec() else {
                return Some(Err(Failure::Raised(
                    "no request-state key is configured on the server".into(),
                )));
            };
            let Some(token) = args.as_str().or_else(|| ctx.request_state()) else {
                return Some(Ok(Value::Null));
            };
            match codec.decode::<Value>(token) {
                Ok(value) => value,
                Err(e) => return Some(Err(invalid(format!("invalid requestState: {e}")))),
            }
        }
        "progress" => {
            progress(
                ctx,
                args["progress"].as_number().cloned().unwrap_or(0.into()),
                args["total"].as_number().cloned(),
                args["message"].as_str(),
            );
            Value::Null
        }
        "log" => {
            let level: LogLevel = match serde_json::from_value(args["level"].clone()) {
                Ok(level) => level,
                Err(e) => return Some(Err(invalid(format!("log level: {e}")))),
            };
            let mut params = LoggingMessageParams::new(level, args["data"].clone());
            if let Some(logger) = args["logger"].as_str() {
                params.logger = Some(logger.to_string());
            }
            log(ctx, params);
            Value::Null
        }
        "notify_tools_list_changed" => json!(ctx.notify_tools_list_changed()),
        "notify_prompts_list_changed" => json!(ctx.notify_prompts_list_changed()),
        "notify_resources_list_changed" => json!(ctx.notify_resources_list_changed()),
        "notify_resource_updated" => {
            json!(ctx.notify_resource_updated(args.as_str().unwrap_or_default()))
        }
        // `{method, params}`, unfiltered, over stdio only: see `stdio_gate::notify`.
        "notify_raw" => json!(crate::stdio_gate::notify(
            args["method"].as_str().unwrap_or_default(),
            &args["params"]
        )),
        _ => return None,
    }))
}

/// Run one context operation. Operations that talk to the client wait for its
/// answer; the rest return at once.
pub async fn ctx_op(ctx: &RequestContext, op: &str, args: Value) -> Result<Value, Failure> {
    if let Some(done) = ctx_op_sync(ctx, op, &args) {
        return done;
    }
    match op {
        "cancelled" => {
            ctx.cancelled().await;
            Ok(Value::Null)
        }
        "sample" => {
            let params = serde_json::from_value(args).map_err(invalid)?;
            let result = ctx.sample(params).await.map_err(rpc)?;
            serde_json::to_value(result).map_err(|e| Failure::Raised(e.to_string()))
        }
        "elicit" => ctx
            .request_raw("elicitation/create", args)
            .await
            .map_err(rpc),
        "list_roots" => ctx.request_raw("roots/list", args).await.map_err(rpc),
        "request" => {
            let method = args["method"]
                .as_str()
                .ok_or_else(|| invalid("request: `method` must be a string"))?
                .to_string();
            ctx.request_raw(&method, args["params"].clone())
                .await
                .map_err(rpc)
        }
        other => Err(Failure::Raised(format!(
            "unknown context operation {other}"
        ))),
    }
}
