//! The wording options of the compat layer, on a real server: `isError`
//! written when false, and the refusals of `resources/read`, `prompts/get`
//! and `tools/call` in the words, with the codes and the data a spec names.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tower_mcp_host::{BoxFuture, Failure, Host, Invocation, Output, Server, ServerSpec};

struct Handlers;

impl Host for Handlers {
    fn invoke(&self, call: Invocation) -> BoxFuture<Result<Output, Failure>> {
        Box::pin(async move {
            match call.handler {
                0 => Ok(Output::Text("plain".into())),
                1 => Ok(Output::Structured(json!({"n": 1}))),
                2 => Err(Failure::Raised("broken".into())),
                // Answers a whole `tools/call` (see `rawMethods`).
                5 => Ok(Output::Structured(
                    json!({"content": [{"type": "text", "text": "whole"}]}),
                )),
                _ => Ok(Output::Text("other".into())),
            }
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
    /// A server with one of everything and the spec members of `options`.
    async fn start(options: Value) -> Running {
        let mut spec = json!({
            "name": "compat-test",
            "tools": [
                {"name": "plain", "handler": 0},
                {"name": "structured", "handler": 1},
                {"name": "broken", "handler": 2},
                {"name": "raw", "handler": 5},
            ],
            "resources": [{"uri": "memo://one", "name": "one", "handler": 3}],
            "prompts": [{"name": "ask", "handler": 4, "arguments": [
                {"name": "topic", "required": true},
                {"name": "it's", "required": true},
                {"name": "tone"},
            ]}],
            "http": {"host": "127.0.0.1", "port": 0},
        });
        for (key, value) in options.as_object().unwrap() {
            spec[key] = value.clone();
        }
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
                .send(
                    &json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
                        "protocolVersion": "2025-06-18",
                        "capabilities": {},
                        "clientInfo": {"name": "test", "version": "1"},
                    }}),
                )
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
        running
            .send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await
            .unwrap();
        running
    }

    async fn send(&self, message: &Value) -> reqwest::Result<reqwest::Response> {
        let mut request = self
            .http
            .post(format!("http://{}/mcp", self.address))
            .header("Accept", "application/json");
        if !self.session.is_empty() {
            request = request.header("mcp-session-id", &self.session);
        }
        request.json(message).send().await
    }

    /// The answer to one request, as the text the server wrote.
    async fn raw(&self, method: &str, params: Value) -> String {
        let message = json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params});
        self.send(&message).await.unwrap().text().await.unwrap()
    }

    /// The `error` member of the answer to one request.
    async fn error(&self, method: &str, params: Value) -> Value {
        let answer: Value = serde_json::from_str(&self.raw(method, params).await).unwrap();
        assert!(answer.get("error").is_some(), "no error in {answer}");
        answer["error"].clone()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn is_error_false_is_written_only_when_asked_for() {
    let quiet = Running::start(json!({})).await;
    let plain = quiet.raw("tools/call", json!({"name": "plain"})).await;
    assert!(!plain.contains("isError"), "{plain}");

    let explicit = Running::start(json!({"explicitIsErrorFalse": true})).await;
    let plain = explicit.raw("tools/call", json!({"name": "plain"})).await;
    assert_eq!(
        plain,
        r#"{"jsonrpc":"2.0","id":7,"result":{"content":[{"type":"text","text":"plain"}],"isError":false}}"#
    );
    let structured = explicit
        .raw("tools/call", json!({"name": "structured"}))
        .await;
    assert!(
        structured.ends_with(r#""isError":false,"structuredContent":{"n":1}}}"#),
        "{structured}"
    );
    // A failed call says so once, as before.
    let broken = explicit.raw("tools/call", json!({"name": "broken"})).await;
    assert_eq!(broken.matches("\"isError\":true").count(), 1, "{broken}");
    assert!(!broken.contains("\"isError\":false"), "{broken}");
    // A call the language side answers whole is a tool result too.
    let whole = Running::start(json!({
        "explicitIsErrorFalse": true,
        "rawMethods": {"tool": "raw", "methods": ["tools/call"]},
    }))
    .await;
    let answer = whole.raw("tools/call", json!({"name": "plain"})).await;
    assert_eq!(
        answer,
        r#"{"jsonrpc":"2.0","id":7,"result":{"content":[{"type":"text","text":"whole"}],"isError":false}}"#
    );
    // And nothing but a tool result gets the member.
    let listed = explicit.raw("tools/list", json!({})).await;
    assert!(!listed.contains("isError"), "{listed}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refusals_are_the_engines_own_without_options() {
    let server = Running::start(json!({})).await;
    assert_eq!(
        server
            .error("resources/read", json!({"uri": "memo://none"}))
            .await,
        json!({"code": -32602, "message": "Resource not found: memo://none", "data": {"uri": "memo://none"}})
    );
    assert_eq!(
        server.error("prompts/get", json!({"name": "none"})).await,
        json!({"code": -32602, "message": "Prompt not found: none"})
    );
    let missing = server
        .error(
            "prompts/get",
            json!({"name": "ask", "arguments": {"tone": "dry"}}),
        )
        .await;
    assert_eq!(
        missing["data"],
        json!({"missingArguments": ["it's", "topic"]})
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refusals_take_the_words_of_the_spec() {
    let server = Running::start(json!({
        "unknownResourceMessage": "Unknown resource: {uri:repr}",
        "unknownPromptMessage": "Unknown prompt: {name:repr}",
        "missingPromptArgumentsMessage": "Missing required arguments: {{names:repr}} of {name} ({names})",
        "missingPromptArgumentsData": false,
        "invalidArgumentsError": "Invalid request parameters",
        "invalidArgumentsData": "",
    }))
    .await;
    // The message changes; code and data stay the engine's.
    assert_eq!(
        server
            .error("resources/read", json!({"uri": "memo://none"}))
            .await,
        json!({"code": -32602, "message": "Unknown resource: 'memo://none'", "data": {"uri": "memo://none"}})
    );
    assert_eq!(
        server.error("prompts/get", json!({"name": "none"})).await,
        json!({"code": -32602, "message": "Unknown prompt: 'none'"})
    );
    assert_eq!(
        server
            .error(
                "prompts/get",
                json!({"name": "ask", "arguments": {"tone": "dry"}})
            )
            .await,
        json!({"code": -32602, "message": "Missing required arguments: {\"it's\", 'topic'} of ask (it's, topic)"})
    );
    let shape = server
        .raw(
            "tools/call",
            json!({"name": "plain", "arguments": "not-an-object"}),
        )
        .await;
    assert_eq!(
        shape,
        r#"{"jsonrpc":"2.0","id":7,"error":{"code":-32602,"message":"Invalid request parameters","data":""}}"#
    );
    // What is served is served as always.
    let read = server
        .raw("resources/read", json!({"uri": "memo://one"}))
        .await;
    assert!(read.contains("\"result\""), "{read}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codes_and_data_combine_with_the_words() {
    let server = Running::start(json!({
        "readErrorCode": 0,
        "unknownResourceCode": -32002,
        "unknownResourceMessage": "Resource not found: Unknown resource: {uri:repr}",
        "unknownPromptMessage": "Unknown prompt: {name}",
        "missingPromptArgumentsMessage": "Error rendering prompt {name:repr}: Missing required arguments: {{names:repr}}",
        "missingPromptArgumentsCode": 7,
    }))
    .await;
    // A changed code comes without data, as it did before the wording options.
    assert_eq!(
        server
            .error("resources/read", json!({"uri": "memo://none"}))
            .await,
        json!({"code": -32002, "message": "Resource not found: Unknown resource: 'memo://none'"})
    );
    assert_eq!(
        server.error("prompts/get", json!({"name": "none"})).await,
        json!({"code": 0, "message": "Unknown prompt: none"})
    );
    assert_eq!(
        server.error("prompts/get", json!({"name": "ask"})).await,
        json!({"code": 7, "message": "Error rendering prompt 'ask': Missing required arguments: {\"it's\", 'topic'}"})
    );

    // A URI with an apostrophe is quoted as Python quotes it.
    assert_eq!(
        server
            .error("resources/read", json!({"uri": "memo://it's"}))
            .await["message"],
        json!("Resource not found: Unknown resource: \"memo://it's\"")
    );

    // Data can be asked for with a changed code, and dropped without one.
    let kept =
        Running::start(json!({"unknownResourceCode": -32002, "unknownResourceData": true})).await;
    assert_eq!(
        kept.error("resources/read", json!({"uri": "memo://none"}))
            .await,
        json!({"code": -32002, "message": "Resource not found: memo://none", "data": {"uri": "memo://none"}})
    );
    let dropped = Running::start(json!({"unknownResourceData": false})).await;
    assert_eq!(
        dropped
            .error("resources/read", json!({"uri": "memo://none"}))
            .await,
        json!({"code": -32602, "message": "Resource not found: memo://none"})
    );
}
