//! Annotation members the engine has no field for are listed all the same:
//! a real server on a free port and a real HTTP client.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tower_mcp_host::{BoxFuture, Failure, Host, Invocation, Output, Server, ServerSpec};

struct Handlers;

impl Host for Handlers {
    fn invoke(&self, call: Invocation) -> BoxFuture<Result<Output, Failure>> {
        Box::pin(async move {
            if call.handler != 9 {
                return Ok(Output::Text("ok".into()));
            }
            // The tool that answers `tools/list` whole, two tools a page.
            assert_eq!(call.args["method"], "tools/list");
            let page = match call.args["params"]["cursor"].as_str() {
                None => json!({ "tools": [
                    { "name": "click", "inputSchema": { "type": "object" },
                      "annotations": { "category": "input", "readOnlyHint": false } },
                    { "name": "plain", "inputSchema": { "type": "object" },
                      "annotations": { "readOnlyHint": true } },
                ], "nextCursor": "second" }),
                Some(_) => json!({ "tools": [
                    { "name": "trace", "inputSchema": { "type": "object" }, "_meta": { "mine": true },
                      "annotations": { "category": "performance", "conditions": ["a", "b"] } },
                ] }),
            };
            Ok(Output::Raw(
                json!({ "content": [], "structuredContent": page }),
            ))
        })
    }
}

struct Running {
    address: SocketAddr,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    http: reqwest::Client,
    session: String,
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

impl Running {
    async fn start(mut spec: Value) -> Running {
        spec["http"]["host"] = json!("127.0.0.1");
        spec["http"]["port"] = json!(0);
        let spec: ServerSpec = serde_json::from_value(spec).unwrap();
        let server = Server::build(spec, Arc::new(Handlers)).unwrap();
        let listener = server.bind().await.unwrap();
        let address = listener.local_addr().unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        tokio::spawn(async move {
            server
                .serve_http(listener, async move {
                    let _ = stopped.await;
                })
                .await
                .unwrap();
        });
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut running = Running {
            address,
            stop: Some(stop),
            http,
            session: String::new(),
        };
        let mut initialized = None;
        for _ in 0..200 {
            let sent = running
                .post()
                .json(
                    &json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
                        "protocolVersion": "2025-06-18",
                        "capabilities": {},
                        "clientInfo": {"name": "test", "version": "1"},
                    }}),
                )
                .send()
                .await;
            if let Ok(response) = sent {
                initialized = Some(response);
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let response = initialized.expect("the server starts");
        running.session = response.headers()["mcp-session-id"]
            .to_str()
            .unwrap()
            .to_owned();
        let done = running
            .post()
            .json(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .send()
            .await
            .unwrap();
        assert!(done.status().is_success());
        running
    }

    fn post(&self) -> reqwest::RequestBuilder {
        let request = self
            .http
            .post(format!("http://{}/mcp", self.address))
            .header("Accept", "application/json, text/event-stream");
        if self.session.is_empty() {
            request
        } else {
            request
                .header("mcp-session-id", &self.session)
                .header("mcp-protocol-version", "2025-06-18")
        }
    }

    /// The result of one `tools/list`, whichever way the answer is framed.
    async fn list(&self, cursor: Option<&str>) -> Value {
        let params = cursor.map_or(json!({}), |cursor| json!({ "cursor": cursor }));
        let response = self
            .post()
            .json(&json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": params}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let sse = response.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/event-stream");
        // The whole body arrives: a wrong `Content-Length` would fail here.
        let body = response.text().await.unwrap();
        assert!(!body.contains("io.tower-mcp/"), "{body}");
        let message: Value = if sse {
            let data = body
                .lines()
                .find_map(|line| line.strip_prefix("data:"))
                .expect("an event");
            serde_json::from_str(data).unwrap()
        } else {
            serde_json::from_str(&body).unwrap()
        };
        assert_eq!(message["id"], 3);
        message["result"].clone()
    }
}

fn registered(http: Value) -> Value {
    json!({
        "name": "extras-test",
        "pageSize": 2,
        "tools": [
            { "name": "a", "handler": 0, "annotations": { "readOnlyHint": true },
              "annotationsExtra": { "category": "one", "conditions": ["x"] } },
            { "name": "b", "handler": 0, "annotations": { "title": "B" } },
            { "name": "c", "handler": 0, "meta": { "mine": 1 }, "annotationsExtra": { "category": "two" } },
        ],
        "http": http,
    })
}

async fn registered_tools_are_listed_with_their_members(http: Value) {
    let running = Running::start(registered(http)).await;
    let first = running.list(None).await;
    assert_eq!(
        first["tools"],
        json!([
            { "name": "a", "inputSchema": { "type": "object", "properties": {} },
              "annotations": { "readOnlyHint": true, "category": "one", "conditions": ["x"] } },
            { "name": "b", "inputSchema": { "type": "object", "properties": {} },
              "annotations": { "title": "B" } },
        ])
    );
    let second = running.list(first["nextCursor"].as_str()).await;
    assert_eq!(
        second["tools"],
        json!([
            { "name": "c", "inputSchema": { "type": "object", "properties": {} },
              "annotations": { "category": "two" }, "_meta": { "mine": 1 } },
        ])
    );
    assert!(second.get("nextCursor").is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn registered_tools_json() {
    registered_tools_are_listed_with_their_members(json!({})).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn registered_tools_sse() {
    registered_tools_are_listed_with_their_members(json!({ "sseResponses": true })).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_the_language_side_answers_keeps_its_members() {
    let running = Running::start(json!({
        "name": "extras-raw-test",
        "tools": [{ "name": "raw", "handler": 9, "rpcErrors": true, "skipInputValidation": true,
            "inputSchema": { "type": "object" } }],
        "rawMethods": { "tool": "raw", "methods": ["tools/list", "tools/call"] },
        "http": {},
    }))
    .await;
    let first = running.list(None).await;
    assert_eq!(
        first,
        json!({ "tools": [
            { "name": "click", "inputSchema": { "type": "object" },
              "annotations": { "readOnlyHint": false, "category": "input" } },
            { "name": "plain", "inputSchema": { "type": "object" },
              "annotations": { "readOnlyHint": true } },
        ], "nextCursor": "second" })
    );
    let second = running.list(Some("second")).await;
    assert_eq!(
        second,
        json!({ "tools": [
            { "name": "trace", "inputSchema": { "type": "object" },
              "annotations": { "category": "performance", "conditions": ["a", "b"] },
              "_meta": { "mine": true } },
        ] })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_without_such_members_is_not_touched() {
    let mut spec = registered(json!({}));
    for tool in spec["tools"].as_array_mut().unwrap() {
        tool.as_object_mut().unwrap().remove("annotationsExtra");
    }
    let running = Running::start(spec).await;
    let first = running.list(None).await;
    assert_eq!(
        first["tools"][0]["annotations"],
        json!({ "readOnlyHint": true })
    );
}
