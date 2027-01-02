//! Progress and log notifications of a call arrive on that call's POST
//! response (SSE), ahead of the result: a real server on a free port and a
//! real HTTP client.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tower_mcp_host::{BoxFuture, Failure, Host, Invocation, Output, Server, ServerSpec, ctx};

struct Handlers;

/// How long the slow tool takes: long enough that "before it finished" can be
/// told from "with the result" on a busy machine.
const SLOW: Duration = Duration::from_millis(1200);

fn op(call: &Invocation, name: &str, args: Value) -> Result<Value, Failure> {
    ctx::ctx_op_sync(&call.ctx, name, &args).expect("a synchronous operation")
}

impl Host for Handlers {
    fn invoke(&self, call: Invocation) -> BoxFuture<Result<Output, Failure>> {
        Box::pin(async move {
            match call.handler {
                // Reports, logs and answers without ever waiting.
                0 => {
                    op(
                        &call,
                        "progress",
                        json!({"progress": 1, "total": 2, "message": "half"}),
                    )?;
                    op(&call, "progress", json!({"progress": 2.5, "total": 5.0}))?;
                    op(
                        &call,
                        "log",
                        json!({"level": "info", "data": "note", "logger": "work"}),
                    )?;
                    Ok(Output::Text("done".into()))
                }
                1 => Ok(Output::Text("plain".into())),
                // Reports, then takes a while.
                2 => {
                    op(&call, "progress", json!({"progress": 1}))?;
                    tokio::time::sleep(SLOW).await;
                    op(&call, "progress", json!({"progress": 2}))?;
                    Ok(Output::Text("slow".into()))
                }
                // Reports, asks the client something, reports again.
                3 => {
                    op(&call, "progress", json!({"progress": 1}))?;
                    let answer = ctx::ctx_op(
                        &call.ctx,
                        "elicit",
                        json!({"message": "name?", "requestedSchema": {"type": "object", "properties": {}}}),
                    )
                    .await?;
                    op(&call, "progress", json!({"progress": 2}))?;
                    Ok(Output::Text(answer["action"].to_string()))
                }
                // Only logs.
                4 => {
                    op(&call, "log", json!({"level": "info", "data": "quiet"}))?;
                    Ok(Output::Text("logged".into()))
                }
                // The typed entry the bindings call.
                _ => {
                    ctx::progress(&call.ctx, 3.into(), Some(4.into()), Some("typed"));
                    Ok(Output::Text("typed".into()))
                }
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

const SSE: &str = "application/json, text/event-stream";

/// A parsed answer: the content type and every JSON-RPC message in it.
struct Reply {
    kind: String,
    messages: Vec<Value>,
}

impl Reply {
    fn is_sse(&self) -> bool {
        self.kind.starts_with("text/event-stream")
    }

    fn methods(&self) -> Vec<&str> {
        self.messages
            .iter()
            .map(|m| m["method"].as_str().unwrap_or("(result)"))
            .collect()
    }

    fn text(&self) -> &str {
        let last = self.messages.last().expect("an answer");
        last["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("no text result in {last}"))
    }
}

fn sse_messages(body: &str) -> Vec<Value> {
    body.split("\n\n")
        .filter_map(|event| {
            let data: Vec<&str> = event
                .lines()
                .filter_map(|line| line.strip_prefix("data:"))
                .map(str::trim_start)
                .collect();
            (!data.is_empty()).then(|| data.join("\n"))
        })
        .filter_map(|data| serde_json::from_str(&data).ok())
        .collect()
}

impl Running {
    async fn start() -> Running {
        Self::start_with(true).await
    }

    async fn start_with(post_notifications: bool) -> Running {
        let spec: ServerSpec = serde_json::from_value(json!({
            "name": "post-stream-test",
            "tools": [
                {"name": "work", "handler": 0},
                {"name": "plain", "handler": 1},
                {"name": "slow", "handler": 2},
                {"name": "ask", "handler": 3},
                {"name": "quiet", "handler": 4},
                {"name": "typed", "handler": 5},
            ],
            "http": {"host": "127.0.0.1", "port": 0, "sampling": true,
                "postNotifications": post_notifications},
        }))
        .unwrap();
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
                .post(SSE)
                .json(
                    &json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
                        "protocolVersion": "2025-06-18",
                        "capabilities": {"elicitation": {}},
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
            .post(SSE)
            .json(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .send()
            .await
            .unwrap();
        assert!(done.status().is_success());
        running
    }

    fn post(&self, accept: &str) -> reqwest::RequestBuilder {
        let request = self
            .http
            .post(format!("http://{}/mcp", self.address))
            .header("Accept", accept);
        if self.session.is_empty() {
            request
        } else {
            request
                .header("mcp-session-id", &self.session)
                .header("mcp-protocol-version", "2025-06-18")
        }
    }

    fn call_body(tool: &str, token: Option<Value>) -> Value {
        let mut params = json!({"name": tool, "arguments": {}});
        if let Some(token) = token {
            params["_meta"] = json!({"progressToken": token});
        }
        json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": params})
    }

    async fn call(&self, tool: &str, token: Option<Value>, accept: &str) -> Reply {
        let response = self
            .post(accept)
            .json(&Self::call_body(tool, token))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let kind = response.headers()["content-type"]
            .to_str()
            .unwrap()
            .to_owned();
        let body = response.text().await.unwrap();
        let messages = if kind.starts_with("text/event-stream") {
            sse_messages(&body)
        } else {
            vec![serde_json::from_str(&body).unwrap()]
        };
        Reply { kind, messages }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn progress_and_log_arrive_on_the_post_before_the_result() {
    let server = Running::start().await;
    let reply = server.call("work", Some(json!("tok")), SSE).await;
    assert!(reply.is_sse(), "{}", reply.kind);
    assert_eq!(
        reply.methods(),
        [
            "notifications/progress",
            "notifications/progress",
            "notifications/message",
            "(result)"
        ]
    );
    // Numbers are written as the handler gave them.
    assert_eq!(
        reply.messages[0].to_string(),
        json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": {
            "progressToken": "tok", "progress": 1, "total": 2, "message": "half"}})
        .to_string()
    );
    assert_eq!(
        reply.messages[1]["params"],
        json!({"progressToken": "tok", "progress": 2.5, "total": 5.0})
    );
    assert_eq!(
        reply.messages[1]["params"]["total"].to_string(),
        "5.0",
        "a float stays a float"
    );
    assert_eq!(
        reply.messages[2]["params"],
        json!({"level": "info", "logger": "work", "data": "note"})
    );
    assert_eq!(reply.messages[3]["id"], 7);
    assert_eq!(reply.text(), "done");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_integer_token_and_the_typed_entry() {
    let server = Running::start().await;
    let reply = server.call("typed", Some(json!(41)), SSE).await;
    assert!(reply.is_sse());
    assert_eq!(
        reply.messages[0]["params"],
        json!({"progressToken": 41, "progress": 3, "total": 4, "message": "typed"})
    );
    assert_eq!(reply.text(), "typed");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_reports_nothing_keeps_its_json_answer() {
    let server = Running::start().await;
    let reply = server.call("plain", Some(json!("tok")), SSE).await;
    assert!(reply.kind.starts_with("application/json"), "{}", reply.kind);
    assert_eq!(reply.text(), "plain");
    // Progress without a token is not sent at all.
    let reply = server.call("slow", None, SSE).await;
    assert!(reply.kind.starts_with("application/json"), "{}", reply.kind);
    assert_eq!(reply.text(), "slow");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_does_not_accept_sse_gets_json() {
    let server = Running::start().await;
    let reply = server
        .call("work", Some(json!("tok")), "application/json")
        .await;
    assert!(reply.kind.starts_with("application/json"), "{}", reply.kind);
    assert_eq!(reply.messages.len(), 1);
    assert_eq!(reply.text(), "done");
}

#[tokio::test(flavor = "multi_thread")]
async fn progress_is_streamed_while_the_handler_runs() {
    let server = Running::start().await;
    let started = Instant::now();
    let mut response = server
        .post(SSE)
        .json(&Running::call_body("slow", Some(json!("t"))))
        .send()
        .await
        .unwrap();
    assert!(
        response.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );
    assert_eq!(response.headers()["mcp-protocol-version"], "2025-06-18");
    let first = response.chunk().await.unwrap().expect("a first event");
    let first_at = started.elapsed();
    let first = sse_messages(std::str::from_utf8(&first).unwrap());
    assert_eq!(first[0]["params"]["progress"], 1);
    assert!(
        first_at < SLOW * 2 / 3,
        "the first report waited for the handler: {first_at:?}"
    );
    let mut rest = String::new();
    while let Some(chunk) = response.chunk().await.unwrap() {
        rest.push_str(std::str::from_utf8(&chunk).unwrap());
    }
    let rest = sse_messages(&rest);
    assert_eq!(rest.len(), 2, "{rest:?}");
    assert_eq!(rest[0]["params"]["progress"], 2);
    assert_eq!(rest[1]["result"]["content"][0]["text"], "slow");
    assert!(started.elapsed() >= SLOW);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_log_level_filter_still_applies() {
    let server = Running::start().await;
    let reply = server.call("quiet", None, SSE).await;
    assert!(reply.is_sse(), "a log message alone makes the answer SSE");
    assert_eq!(reply.methods(), ["notifications/message", "(result)"]);
    assert_eq!(
        reply.messages[0]["params"],
        json!({"level": "info", "data": "quiet"})
    );

    let set = server
        .post(SSE)
        .json(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "logging/setLevel",
            "params": {"level": "error"}}),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(set.status(), 200);
    let reply = server.call("quiet", None, SSE).await;
    assert!(reply.kind.starts_with("application/json"), "{}", reply.kind);
    assert_eq!(reply.text(), "logged");
}

/// The engine turns a POST into SSE itself to ask the client something. What
/// the handler reports before and after still arrives, in order, on the same
/// response.
#[tokio::test(flavor = "multi_thread")]
async fn progress_around_a_request_to_the_client() {
    let server = Running::start().await;
    let mut response = server
        .post(SSE)
        .json(&Running::call_body("ask", Some(json!("t"))))
        .send()
        .await
        .unwrap();
    let mut seen: Vec<Value> = Vec::new();
    let mut text = String::new();
    let mut answered = false;
    while let Some(chunk) = tokio::time::timeout(Duration::from_secs(10), response.chunk())
        .await
        .expect("the stream moves")
        .unwrap()
    {
        text.push_str(std::str::from_utf8(&chunk).unwrap());
        while let Some(end) = text.find("\n\n") {
            let event: String = text.drain(..end + 2).collect();
            seen.extend(sse_messages(&event));
        }
        let ask = seen
            .iter()
            .find(|m| m["method"] == "elicitation/create")
            .cloned();
        if let (Some(ask), false) = (ask, answered) {
            answered = true;
            let sent = server
                .post(SSE)
                .json(&json!({"jsonrpc": "2.0", "id": ask["id"],
                    "result": {"action": "accept", "content": {}}}))
                .send()
                .await
                .unwrap();
            assert!(sent.status().is_success(), "{}", sent.status());
        }
    }
    let methods: Vec<&str> = seen
        .iter()
        .map(|m| m["method"].as_str().unwrap_or("(result)"))
        .collect();
    assert_eq!(
        methods,
        [
            "notifications/progress",
            "elicitation/create",
            "notifications/progress",
            "(result)"
        ],
        "{seen:?}"
    );
    assert_eq!(seen[0]["params"]["progress"], 1);
    assert_eq!(seen[2]["params"]["progress"], 2);
    assert_eq!(seen[3]["result"]["content"][0]["text"], "\"accept\"");
}

/// `postNotifications: false` is the engine as it is: the answer is JSON and
/// the notifications are left to the GET stream.
#[tokio::test(flavor = "multi_thread")]
async fn the_switch_turns_it_off() {
    let server = Running::start_with(false).await;
    let reply = server.call("work", Some(json!("tok")), SSE).await;
    assert!(reply.kind.starts_with("application/json"), "{}", reply.kind);
    assert_eq!(reply.messages.len(), 1);
    assert_eq!(reply.text(), "done");
}

/// Several small events on one response must not wait for each other: with
/// Nagle's algorithm on the accepted socket each one waits for the client's
/// delayed ACK of the one before, about 40 ms a call on Linux.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_reports_is_not_held_up_by_the_socket() {
    let server = Running::start().await;
    let mut took = Vec::new();
    for _ in 0..9 {
        let started = Instant::now();
        let reply = server.call("work", Some(json!("t")), SSE).await;
        took.push(started.elapsed());
        assert_eq!(reply.messages.len(), 4);
    }
    took.sort();
    assert!(
        took[4] < Duration::from_millis(25),
        "median of nine calls that do no work: {:?}",
        took[4]
    );
}
