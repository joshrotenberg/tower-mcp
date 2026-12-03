//! A request's `_meta` reaches handlers and middleware as the client sent it,
//! including keys this crate does not recognize (#1740).

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tower::Layer;
use tower_mcp::extract::{Context, RawArgs};
use tower_mcp::protocol::McpNotification;
use tower_mcp::{
    CallToolResult, GetPromptResult, JsonRpcRequest, JsonRpcResponse, JsonRpcService, McpRouter,
    PromptBuilder, ReadResourceResult, RequestContext, ResourceBuilder, RouterRequest,
    StdioTransport, ToolBuilder,
};

/// The `_meta` Codex CLI 0.173.0 sends with `tools/call`.
fn codex_meta() -> Value {
    json!({
        "progressToken": 1,
        "callId": "exec-1",
        "threadId": "thread-1",
        "sessionId": "session-1",
        "x-codex-turn-metadata": { "session_id": "session-1", "turn_id": "turn-1" }
    })
}

/// What a handler saw, as the JSON text it returns.
fn describe(ctx: &RequestContext) -> String {
    json!(ctx.request_meta()).to_string()
}

fn router() -> McpRouter {
    McpRouter::new()
        .server_info("request-meta-test", "0.0.0")
        .tool(
            ToolBuilder::new("probe")
                .description("Reports the request metadata")
                .extractor_handler((), |ctx: Context, RawArgs(_): RawArgs| async move {
                    Ok(CallToolResult::text(describe(&ctx)))
                })
                .build(),
        )
        .resource(
            ResourceBuilder::new("probe://meta")
                .name("probe")
                .handler_with_context(|ctx| async move {
                    Ok(ReadResourceResult::text("probe://meta", describe(&ctx)))
                })
                .build(),
        )
        .prompt(
            PromptBuilder::new("probe")
                .handler_with_context(|ctx, _args| async move {
                    Ok(GetPromptResult::user_message(describe(&ctx)))
                })
                .build(),
        )
}

async fn initialize<S>(service: &mut JsonRpcService<S>, router: &McpRouter)
where
    S: tower::Service<
            RouterRequest,
            Response = tower_mcp::RouterResponse,
            Error = std::convert::Infallible,
        > + Clone
        + Send
        + 'static,
    S::Future: Send,
{
    let init = JsonRpcRequest::new(1, "initialize").with_params(json!({
        "protocolVersion": "2025-11-25",
        "capabilities": {},
        "clientInfo": { "name": "test", "version": "1.0" }
    }));
    let response = service.call_single(init).await.unwrap();
    assert!(matches!(response, JsonRpcResponse::Result(_)));
    router.handle_notification(McpNotification::Initialized);
}

async fn send(service: &mut JsonRpcService<McpRouter>, method: &str, params: Value) -> Value {
    let request = JsonRpcRequest::new(7, method).with_params(params);
    match service.call_single(request).await.unwrap() {
        JsonRpcResponse::Result(result) => result.result,
        other => panic!("expected a result, got {other:?}"),
    }
}

/// Call the tool, resource, and prompt with `meta` and return what each saw.
async fn probe_all(service: &mut JsonRpcService<McpRouter>, meta: &Value) -> [Value; 3] {
    let tool = send(
        service,
        "tools/call",
        json!({ "name": "probe", "arguments": {}, "_meta": meta }),
    )
    .await;
    let resource = send(
        service,
        "resources/read",
        json!({ "uri": "probe://meta", "_meta": meta }),
    )
    .await;
    let prompt = send(
        service,
        "prompts/get",
        json!({ "name": "probe", "arguments": {}, "_meta": meta }),
    )
    .await;
    [
        &tool["content"][0]["text"],
        &resource["contents"][0]["text"],
        &prompt["messages"][0]["content"]["text"],
    ]
    .map(|text| serde_json::from_str(text.as_str().unwrap()).unwrap())
}

#[tokio::test]
async fn stdio_tool_reads_an_unrecognized_key() {
    let mut transport = StdioTransport::new(router());
    let (mut stdin, server_stdin) = tokio::io::duplex(16 * 1024);
    let (server_stdout, stdout) = tokio::io::duplex(16 * 1024);
    let server = tokio::spawn(async move {
        transport
            .run_with_streams(server_stdin, server_stdout)
            .await
    });
    let mut stdout = BufReader::new(stdout).lines();

    let init = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": { "name": "codex", "version": "0.173.0" }
        }
    });
    stdin
        .write_all(format!("{init}\n").as_bytes())
        .await
        .unwrap();
    stdout.next_line().await.unwrap().expect("initialize reply");

    let initialized = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    let call = json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": { "name": "probe", "arguments": {}, "_meta": codex_meta() }
    });
    stdin
        .write_all(format!("{initialized}\n{call}\n").as_bytes())
        .await
        .unwrap();
    let reply = stdout.next_line().await.unwrap().expect("tool reply");
    let reply: Value = serde_json::from_str(&reply).unwrap();
    let seen: Value = serde_json::from_str(
        reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{reply}")),
    )
    .unwrap();
    assert_eq!(seen["threadId"], "thread-1");
    assert_eq!(seen, codex_meta());

    drop(stdin);
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn legacy_handlers_see_the_whole_object() {
    let router = router();
    let mut service = JsonRpcService::new(router.clone());
    initialize(&mut service, &router).await;
    for seen in probe_all(&mut service, &codex_meta()).await {
        assert_eq!(seen, codex_meta());
    }
}

#[cfg(feature = "stateless")]
#[tokio::test]
async fn modern_handlers_see_the_whole_object() {
    let mut meta = codex_meta();
    meta["io.modelcontextprotocol/protocolVersion"] =
        json!(tower_mcp::protocol::PROTOCOL_VERSION_2026_07_28);
    meta["io.modelcontextprotocol/clientCapabilities"] = json!({});
    let mut service = JsonRpcService::new(router());
    for seen in probe_all(&mut service, &meta).await {
        assert_eq!(seen, meta);
    }
}

#[tokio::test]
async fn absent_meta_is_none_and_does_not_carry_over() {
    let router = router();
    let mut service = JsonRpcService::new(router.clone());
    initialize(&mut service, &router).await;
    probe_all(&mut service, &codex_meta()).await;
    let result = send(
        &mut service,
        "tools/call",
        json!({ "name": "probe", "arguments": {} }),
    )
    .await;
    assert_eq!(result["content"][0]["text"], "null");
}

#[tokio::test]
async fn middleware_reads_the_request_meta() {
    let seen = Arc::new(Mutex::new(None));
    let captured = seen.clone();
    let router = router();
    let layered = tower::util::MapRequestLayer::new(move |request: RouterRequest| {
        if let Some(meta) = request.request_meta() {
            *captured.lock().unwrap() = meta.get("threadId").cloned();
        }
        request
    })
    .layer(router.clone());
    let mut service = JsonRpcService::new(layered);
    initialize(&mut service, &router).await;
    let request = JsonRpcRequest::new(2, "tools/call")
        .with_params(json!({ "name": "probe", "arguments": {}, "_meta": codex_meta() }));
    service.call_single(request).await.unwrap();
    assert_eq!(*seen.lock().unwrap(), Some(json!("thread-1")));
}

/// The HTTP session path dispatches requests through its own handler.
#[cfg(feature = "http")]
#[tokio::test]
async fn http_session_tool_sees_the_whole_object() {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;
    use tower_mcp::HttpTransport;

    let app = HttpTransport::new(router())
        .disable_origin_validation()
        .into_router();
    let post = |session: Option<&str>, body: Value| {
        let mut request = Request::builder()
            .method("POST")
            .uri("/")
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream");
        if let Some(session) = session {
            request = request.header("Mcp-Session-Id", session);
        }
        app.clone()
            .oneshot(request.body(Body::from(body.to_string())).unwrap())
    };

    let response = post(
        None,
        json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "1.0" }
            }
        }),
    )
    .await
    .unwrap();
    let session = response.headers()["mcp-session-id"]
        .to_str()
        .unwrap()
        .to_string();
    post(
        Some(&session),
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .await
    .unwrap();

    let response = post(
        Some(&session),
        json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": { "name": "probe", "arguments": {}, "_meta": codex_meta() }
        }),
    )
    .await
    .unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let body = String::from_utf8(bytes.to_vec()).unwrap();
    // The reply is JSON or a single SSE event.
    let json = body
        .lines()
        .find_map(|line| {
            line.strip_prefix("data: ")
                .filter(|data| data.starts_with('{'))
        })
        .unwrap_or(&body);
    let reply: Value = serde_json::from_str(json).unwrap_or_else(|e| panic!("{e}: {body}"));
    let text = reply["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(serde_json::from_str::<Value>(text).unwrap(), codex_meta());
}
