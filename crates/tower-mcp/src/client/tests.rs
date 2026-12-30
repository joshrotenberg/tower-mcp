//! Unit tests for [`McpClient`](super::McpClient) and its message loop.
//!
//! Moved out in #1256. A sibling module rather than an integration
//! test because these reach private items.

use super::*;
use async_trait::async_trait;
use std::sync::Mutex;
use std::time::Duration;

/// Mock transport for testing that auto-responds to requests.
///
/// When the client sends a request via `send()`, the mock extracts the
/// request ID, pairs it with the next preconfigured response, and feeds
/// it back through a channel that `recv()` awaits on. This ensures
/// `recv()` blocks when no messages are available (instead of returning
/// EOF), keeping the background message loop alive.
struct MockTransport {
    /// Pre-configured result or error replies (not full envelopes).
    responses: Arc<Mutex<Vec<MockReply>>>,
    /// Index of the next response to use.
    response_idx: Arc<std::sync::atomic::AtomicUsize>,
    /// Channel sender for feeding responses back to `recv()`.
    incoming_tx: mpsc::Sender<String>,
    /// Channel receiver for `recv()` to await on.
    incoming_rx: mpsc::Receiver<String>,
    /// Collected outgoing messages from `send()`.
    outgoing: Arc<Mutex<Vec<String>>>,
    connected: Arc<AtomicBool>,
    /// Error to return from the next notification send.
    notification_error: Arc<Mutex<Option<Error>>>,
}

enum MockReply {
    Result(serde_json::Value),
    Error(JsonRpcError),
    /// A result delivered after the delay, for paused-clock tests.
    #[allow(dead_code)]
    Delayed(std::time::Duration, serde_json::Value),
}

#[allow(dead_code)]
impl MockTransport {
    fn new() -> Self {
        let (tx, rx) = mpsc::channel(32);
        Self {
            responses: Arc::new(Mutex::new(Vec::new())),
            response_idx: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            incoming_tx: tx,
            incoming_rx: rx,
            outgoing: Arc::new(Mutex::new(Vec::new())),
            connected: Arc::new(AtomicBool::new(true)),
            notification_error: Arc::new(Mutex::new(None)),
        }
    }

    /// Create a mock that auto-responds with the given result payloads.
    ///
    /// When `send()` receives a JSON-RPC request, it extracts the request
    /// ID and pairs it with the next response from this list, sending the
    /// complete JSON-RPC response through the channel for `recv()`.
    fn with_responses(responses: Vec<serde_json::Value>) -> Self {
        let (tx, rx) = mpsc::channel(32);
        Self {
            responses: Arc::new(Mutex::new(
                responses.into_iter().map(MockReply::Result).collect(),
            )),
            response_idx: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            incoming_tx: tx,
            incoming_rx: rx,
            outgoing: Arc::new(Mutex::new(Vec::new())),
            connected: Arc::new(AtomicBool::new(true)),
            notification_error: Arc::new(Mutex::new(None)),
        }
    }

    fn with_replies(responses: Vec<MockReply>) -> Self {
        let (tx, rx) = mpsc::channel(32);
        Self {
            responses: Arc::new(Mutex::new(responses)),
            response_idx: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            incoming_tx: tx,
            incoming_rx: rx,
            outgoing: Arc::new(Mutex::new(Vec::new())),
            connected: Arc::new(AtomicBool::new(true)),
            notification_error: Arc::new(Mutex::new(None)),
        }
    }
}

#[async_trait]
impl ClientTransport for MockTransport {
    async fn send(&mut self, message: &str) -> Result<()> {
        self.outgoing.lock().unwrap().push(message.to_string());

        // Parse the outgoing message to extract the request ID
        if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(message) {
            if parsed.get("id").is_none()
                && let Some(error) = self.notification_error.lock().unwrap().take()
            {
                if matches!(error, Error::Transport(_)) {
                    self.connected.store(false, Ordering::Relaxed);
                }
                return Err(error);
            }
            // Only respond to requests (messages with an id and method)
            if let Some(id) = parsed.get("id") {
                let idx = self
                    .response_idx
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let responses = self.responses.lock().unwrap();
                if let Some(reply) = responses.get(idx) {
                    let response = match reply {
                        MockReply::Result(result) | MockReply::Delayed(_, result) => {
                            serde_json::json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": result
                            })
                        }
                        MockReply::Error(error) => serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": error
                        }),
                    };
                    if let MockReply::Delayed(delay, _) = reply {
                        let delay = *delay;
                        let incoming_tx = self.incoming_tx.clone();
                        tokio::spawn(async move {
                            tokio::time::sleep(delay).await;
                            let _ = incoming_tx.send(response.to_string()).await;
                        });
                    } else {
                        let _ = self.incoming_tx.try_send(response.to_string());
                    }
                }
            }
        }

        Ok(())
    }

    async fn recv(&mut self) -> Result<Option<String>> {
        // Await on the channel -- blocks until a message is available
        // or the sender is dropped (returns None = EOF).
        match self.incoming_rx.recv().await {
            Some(msg) => Ok(Some(msg)),
            None => Ok(None),
        }
    }

    fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Relaxed)
    }

    async fn close(&mut self) -> Result<()> {
        self.connected.store(false, Ordering::Relaxed);
        Ok(())
    }
}

fn mock_initialize_response() -> serde_json::Value {
    serde_json::json!({
        "protocolVersion": "2025-11-25",
        "serverInfo": {
            "name": "test-server",
            "version": "1.0.0"
        },
        "capabilities": {
            "tools": {}
        }
    })
}

#[derive(Debug, PartialEq)]
struct ReviewedToolCall {
    name: String,
    arguments: Option<serde_json::Value>,
    params: serde_json::Value,
    task_augmented: bool,
    protocol_version: Option<String>,
    generation: u64,
}

struct RecordingToolCallPolicy {
    reviewed: Arc<Mutex<Vec<ReviewedToolCall>>>,
    allow_count: usize,
}

#[async_trait]
impl ToolCallPolicy for RecordingToolCallPolicy {
    async fn authorize(&self, call: ToolCallContext<'_>) -> ToolCallDecision {
        let mut reviewed = self.reviewed.lock().unwrap();
        reviewed.push(ReviewedToolCall {
            name: call.name.into(),
            arguments: call.arguments.cloned(),
            params: call.params.clone(),
            task_augmented: call.task_augmented,
            protocol_version: call.protocol_version.map(str::to_owned),
            generation: call.connection_generation,
        });
        if reviewed.len() <= self.allow_count {
            ToolCallDecision::Allow
        } else {
            ToolCallDecision::Deny {
                reason: "blocked by test policy".into(),
            }
        }
    }
}

fn outbound_tool_calls(outgoing: &Mutex<Vec<String>>) -> Vec<serde_json::Value> {
    outgoing
        .lock()
        .unwrap()
        .iter()
        .map(|frame| serde_json::from_str::<serde_json::Value>(frame).unwrap())
        .filter(|frame| frame["method"] == "tools/call")
        .collect()
}

fn assert_tool_call_denied<T: std::fmt::Debug>(result: Result<T>, expected_name: &str) {
    match result.expect_err("expected a local policy denial") {
        Error::ToolCallDenied { name, reason } => {
            assert_eq!(name, expected_name);
            assert_eq!(reason, "blocked by test policy");
        }
        error => panic!("unexpected error: {error:?}"),
    }
}

#[tokio::test]
async fn tool_call_policy_covers_legacy_helpers_and_raw_requests() {
    use serde_json::json;

    let name = "files/Write.v1";
    let arguments = json!({"path": "notes.txt"});
    let raw = json!({"name": name, "task": null, "_meta": {"example.com/context": 42}});
    let ordinary = json!({"name": name, "arguments": arguments});
    let once = json!({"name": name, "arguments": arguments, "requestState": "opaque"});
    let task = json!({"name": name, "arguments": arguments, "task": {"ttl": 500}});
    let expected = [&ordinary, &ordinary, &once, &ordinary, &task, &raw];

    for allow in [false, true] {
        let complete = json!({"content": [{"type": "text", "text": "done"}]});
        let created = json!({"task": {
            "taskId": "task-legacy", "status": "working", "ttl": 500,
            "createdAt": "2026-07-31T00:00:00Z", "lastUpdatedAt": "2026-07-31T00:00:00Z"
        }});
        let transport = MockTransport::with_responses(vec![
            mock_initialize_response(),
            complete.clone(),
            complete.clone(),
            complete.clone(),
            complete.clone(),
            created,
            complete,
        ]);
        let outgoing = transport.outgoing.clone();
        let reviewed = Arc::new(Mutex::new(Vec::new()));
        let client = McpClient::builder()
            .tool_call_policy(RecordingToolCallPolicy {
                reviewed: reviewed.clone(),
                allow_count: if allow { expected.len() } else { 0 },
            })
            .connect_simple(transport)
            .await
            .unwrap();
        client.initialize("test-client", "1.0.0").await.unwrap();
        let initial_id = client.session.next_request_id.load(Ordering::Relaxed);

        let results = [
            client.call_tool(name, arguments.clone()).await.map(drop),
            client
                .call_tool_text(name, arguments.clone())
                .await
                .map(drop),
            client
                .call_tool_once(name, arguments.clone(), None, Some("opaque".into()))
                .await
                .map(drop),
            client
                .call_tool_once_task_aware(name, arguments.clone(), None, None)
                .await
                .map(drop),
            client
                .call_tool_as_task(name, arguments.clone(), Some(500))
                .await
                .map(drop),
            client
                .request::<_, CallToolResult>("tools/call", &raw)
                .await
                .map(drop),
        ];

        let reviewed = reviewed.lock().unwrap();
        assert_eq!(reviewed.len(), expected.len());
        for (call, params) in reviewed.iter().zip(expected) {
            assert_eq!(&call.params, params);
            assert_eq!(call.name, name);
            assert_eq!(call.arguments.as_ref(), params.get("arguments"));
            assert_eq!(call.task_augmented, params["task"].is_object());
            assert_eq!(call.protocol_version.as_deref(), Some("2025-11-25"));
            assert_eq!(call.generation, 0);
        }
        let frames = outbound_tool_calls(&outgoing);
        if allow {
            assert!(results.into_iter().all(|result| result.is_ok()));
            assert_eq!(frames.len(), expected.len());
            for (frame, params) in frames.iter().zip(expected) {
                assert!(frame["id"].is_number());
                assert_eq!(&frame["params"], params);
            }
        } else {
            for result in results {
                assert_tool_call_denied(result, name);
            }
            assert!(frames.is_empty());
            assert_eq!(
                client.session.next_request_id.load(Ordering::Relaxed),
                initial_id
            );
        }
    }
}

#[tokio::test]
async fn tool_call_policy_rejects_malformed_raw_requests_and_notifications() {
    use serde_json::{Value, json};

    let transport = MockTransport::with_responses(vec![mock_initialize_response(), json!({})]);
    let outgoing = transport.outgoing.clone();
    let reviewed = Arc::new(Mutex::new(Vec::new()));
    let client = McpClient::builder()
        .tool_call_policy(RecordingToolCallPolicy {
            reviewed: reviewed.clone(),
            allow_count: usize::MAX,
        })
        .connect_simple(transport)
        .await
        .unwrap();
    client.initialize("test-client", "1.0.0").await.unwrap();

    for params in [
        json!(null),
        json!(["files/list"]),
        json!({}),
        json!({"name": 123}),
        json!({"name": ""}),
        json!({"name": "files/list", "requestState": 123}),
        json!({"name": "files/list", "task": {"ttl": "invalid"}}),
        json!({"name": "files/list", "task": []}),
    ] {
        let result = client.request::<_, Value>("tools/call", &params).await;
        assert!(
            matches!(result, Err(Error::JsonRpc(error)) if error.code == ErrorCode::InvalidParams.code())
        );
    }
    let result = client
        .notify("tools/call", &json!({"name": "files/list"}))
        .await;
    assert!(
        matches!(result, Err(Error::JsonRpc(error)) if error.code == ErrorCode::InvalidRequest.code())
    );
    client.ping().await.unwrap();

    assert!(reviewed.lock().unwrap().is_empty());
    assert!(outbound_tool_calls(&outgoing).is_empty());
}

#[tokio::test]
async fn raw_tool_calls_reach_transport_without_a_policy() {
    use serde_json::{Value, json};

    let transport = MockTransport::with_responses(vec![mock_initialize_response(), json!({})]);
    let outgoing = transport.outgoing.clone();
    let client = McpClient::connect(transport).await.unwrap();
    client.initialize("test-client", "1.0.0").await.unwrap();

    let notification = json!({"name": "work"});
    client.notify("tools/call", &notification).await.unwrap();
    let malformed = json!({"name": 42});
    let _: Value = client.request("tools/call", &malformed).await.unwrap();
    let frames = outbound_tool_calls(&outgoing);
    assert_eq!(frames.len(), 2);
    assert!(frames[0].get("id").is_none());
    assert_eq!(frames[0]["params"], notification);
    assert!(frames[1]["id"].is_number());
    assert_eq!(frames[1]["params"], malformed);
}

#[tokio::test]
async fn tool_call_policy_rechecks_legacy_session_replay() {
    for allow_replay in [false, true] {
        let transport = MockTransport::with_replies(vec![
            MockReply::Result(mock_initialize_response()),
            MockReply::Error(JsonRpcError::session_not_found()),
            MockReply::Result(mock_initialize_response()),
            MockReply::Result(serde_json::json!({"content": []})),
        ]);
        let outgoing = transport.outgoing.clone();
        let reviewed = Arc::new(Mutex::new(Vec::new()));
        let mut client = McpClient::builder()
            .request_progress()
            .tool_call_policy(RecordingToolCallPolicy {
                reviewed: reviewed.clone(),
                allow_count: 1 + usize::from(allow_replay),
            })
            .connect_simple(transport)
            .await
            .unwrap();
        client.supports_session_recovery = true;
        client.initialize("test-client", "1.0.0").await.unwrap();

        let result = client.call_tool("work", serde_json::json!({})).await;
        let frames = outbound_tool_calls(&outgoing);
        let reviewed = reviewed.lock().unwrap();
        let [first, second] = reviewed.as_slice() else {
            panic!("expected two policy decisions: {reviewed:?}");
        };
        assert_eq!(first.name, second.name);
        assert_eq!(first.arguments, second.arguments);
        assert_eq!(second.generation, first.generation + 1);
        assert_ne!(
            first.params["_meta"]["progressToken"],
            second.params["_meta"]["progressToken"]
        );
        if allow_replay {
            result.unwrap();
            assert_eq!(frames.len(), 2);
            assert_eq!(frames[1]["params"], second.params);
        } else {
            assert_tool_call_denied(result, "work");
            assert_eq!(frames.len(), 1);
        }
        assert_eq!(frames[0]["params"], first.params);
    }
}

#[derive(Default)]
struct PendingToolCallPolicy {
    started: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

#[async_trait]
impl ToolCallPolicy for PendingToolCallPolicy {
    async fn authorize(&self, _call: ToolCallContext<'_>) -> ToolCallDecision {
        self.started.notify_one();
        self.release.notified().await;
        ToolCallDecision::Allow
    }
}

#[tokio::test]
async fn tool_call_policy_recovers_from_expiry_before_dispatch() {
    for expires_during_approval in [false, true] {
        let transport = MockTransport::with_responses(vec![
            mock_initialize_response(),
            mock_initialize_response(),
            serde_json::json!({"content": [{"type": "text", "text": "done"}]}),
        ]);
        let outgoing = transport.outgoing.clone();
        let policy = Arc::new(PendingToolCallPolicy::default());
        let mut client = McpClient::builder()
            .tool_call_policy(policy.clone())
            .connect_simple(transport)
            .await
            .unwrap();
        client.supports_session_recovery = true;
        client.initialize("test-client", "1.0.0").await.unwrap();

        let initial_generation = client.session.generation.load(Ordering::Acquire);
        if !expires_during_approval {
            client.session.expired.store(true, Ordering::Release);
        }
        let approval = async {
            policy.started.notified().await;
            if expires_during_approval {
                assert_eq!(
                    client.session.generation.load(Ordering::Acquire),
                    initial_generation
                );
                client.session.expired.store(true, Ordering::Release);
                policy.release.notify_one();
                policy.started.notified().await;
            }
            assert_eq!(
                client.session.generation.load(Ordering::Acquire),
                initial_generation + 1
            );
            assert!(outbound_tool_calls(&outgoing).is_empty());
            policy.release.notify_one();
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(client.call_tool("work", serde_json::json!({})), approval)
        })
        .await
        .expect("policy should be asked after recovery");
        assert_eq!(result.unwrap().first_text(), Some("done"));
        assert_eq!(outbound_tool_calls(&outgoing).len(), 1);
    }
}

#[tokio::test]
async fn tool_call_policy_discards_pending_approval_on_reset() {
    let transport = MockTransport::with_responses(vec![
        mock_initialize_response(),
        mock_initialize_response(),
        serde_json::json!({"content": []}),
    ]);
    let outgoing = transport.outgoing.clone();
    let policy = Arc::new(PendingToolCallPolicy::default());
    let client = McpClient::builder()
        .tool_call_policy(policy.clone())
        .connect_simple(transport)
        .await
        .unwrap();
    let initial_id = client.session.next_request_id.load(Ordering::Relaxed);
    client.initialize("test-client", "1.0.0").await.unwrap();

    let reset = async {
        policy.started.notified().await;
        assert!(outbound_tool_calls(&outgoing).is_empty());
        client.session.reset_transport(false).await.unwrap();
        client.initialize("test-client", "1.0.0").await.unwrap();
        policy.release.notify_one();
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(client.call_tool("work", serde_json::json!({})), reset)
    })
    .await
    .expect("approval and reset should both finish");
    assert!(matches!(result, Err(Error::ToolCallContextChanged)));
    assert!(outbound_tool_calls(&outgoing).is_empty());
    assert_eq!(
        client.session.next_request_id.load(Ordering::Relaxed),
        initial_id + 2,
        "only the initial and replacement initialize requests allocate IDs"
    );
}

#[tokio::test]
async fn tool_call_policy_discards_queued_approval_after_reset() {
    let transport = MockTransport::with_responses(vec![
        mock_initialize_response(),
        serde_json::json!({"content": []}),
    ]);
    let outgoing = transport.outgoing.clone();
    let reviewed = Arc::new(Mutex::new(Vec::new()));
    let client = McpClient::builder()
        .tool_call_policy(RecordingToolCallPolicy {
            reviewed: reviewed.clone(),
            allow_count: 1,
        })
        .connect_simple(transport)
        .await
        .unwrap();
    client.initialize("test-client", "1.0.0").await.unwrap();

    // Queue the reset and the approved request without yielding to the
    // current-thread message loop. It will handle the reset first.
    let command_tx = &client.session.command_tx;
    let capacity = command_tx.capacity();
    let (done_tx, done_rx) = oneshot::channel();
    assert!(
        command_tx
            .try_send(LoopCommand::ResetSession {
                end_on_server: false,
                done_tx,
            })
            .is_ok()
    );
    let mut call = std::pin::pin!(client.call_tool("work", serde_json::json!({})));
    tokio::select! {
        biased;
        result = &mut call => panic!("request finished before the message loop ran: {result:?}"),
        _ = std::future::ready(()) => {}
    }
    assert_eq!(reviewed.lock().unwrap().len(), 1);
    assert_eq!(command_tx.capacity(), capacity - 2);

    let result = tokio::time::timeout(Duration::from_secs(5), async {
        done_rx.await.unwrap();
        call.await
    })
    .await
    .expect("message loop should reject the stale request");
    assert!(matches!(result, Err(Error::ToolCallContextChanged)));
    assert!(outbound_tool_calls(&outgoing).is_empty());
}

#[tokio::test]
async fn pending_tool_call_policy_allows_other_traffic_and_can_be_cancelled() {
    let transport = MockTransport::with_responses(vec![
        mock_initialize_response(),
        serde_json::json!({}),
        serde_json::json!({}),
    ]);
    let outgoing = transport.outgoing.clone();
    let policy = Arc::new(PendingToolCallPolicy::default());
    let client = McpClient::builder()
        .tool_call_policy(policy.clone())
        .connect_simple(transport)
        .await
        .unwrap();
    client.initialize("test-client", "1.0.0").await.unwrap();

    tokio::time::timeout(Duration::from_secs(5), async {
        let mut call = std::pin::pin!(client.call_tool("work", serde_json::json!({})));
        tokio::select! {
            result = &mut call => panic!("tool call finished during approval: {result:?}"),
            _ = async {
                policy.started.notified().await;
                client.ping().await.unwrap();
            } => {}
        }
    })
    .await
    .expect("ping should finish while the approval is pending");
    client.shutdown().await.unwrap();

    let frames: Vec<_> = outgoing
        .lock()
        .unwrap()
        .iter()
        .map(|frame| serde_json::from_str::<serde_json::Value>(frame).unwrap())
        .collect();
    assert!(frames.iter().any(|frame| frame["method"] == "ping"));
    assert!(frames.iter().all(|frame| {
        frame["method"] != "tools/call" && frame["method"] != "notifications/cancelled"
    }));
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test]
async fn tool_call_policy_covers_final_task_creation() {
    use serde_json::json;

    let name = "files/Write.v1";
    for allow in [false, true] {
        let transport = MockTransport::with_responses(vec![
            final_discover_result(),
            json!({
                "resultType": "task",
                "taskId": "task-final",
                "status": "working",
                "createdAt": "2026-07-31T00:00:00Z",
                "lastUpdatedAt": "2026-07-31T00:00:00Z",
                "ttlMs": null,
                "pollIntervalMs": 50
            }),
        ]);
        let outgoing = transport.outgoing.clone();
        let reviewed = Arc::new(Mutex::new(Vec::new()));
        let client = McpClient::builder()
            .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
            .with_tasks()
            .request_log_level(LogLevel::Warning)
            .tool_call_policy(RecordingToolCallPolicy {
                reviewed: reviewed.clone(),
                allow_count: usize::from(allow),
            })
            .connect_simple(transport)
            .await
            .unwrap();
        client.discover("test-client", "1.0.0").await.unwrap();
        let invalid = client
            .request::<_, serde_json::Value>("tools/call", &json!({"name": name, "task": {}}))
            .await;
        assert!(
            matches!(invalid, Err(Error::JsonRpc(error)) if error.code == ErrorCode::InvalidParams.code())
        );
        let result = client.call_tool_as_task(name, json!(null), None).await;

        let reviewed = reviewed.lock().unwrap();
        let [call] = reviewed.as_slice() else {
            panic!("expected one policy decision: {reviewed:?}");
        };
        assert_eq!(call.name, name);
        assert_eq!(call.arguments, Some(json!(null)));
        assert_eq!(call.protocol_version.as_deref(), Some("2026-07-28"));
        assert!(!call.task_augmented);
        assert!(call.params.get("task").is_none());
        assert_eq!(
            call.params["_meta"]["io.modelcontextprotocol/logLevel"],
            "warning"
        );
        let frames = outbound_tool_calls(&outgoing);
        if allow {
            assert_eq!(result.unwrap().task.task_id, "task-final");
            assert_eq!(frames.len(), 1);
            assert_eq!(frames[0]["params"], call.params);
        } else {
            assert_tool_call_denied(result, name);
            assert!(frames.is_empty());
        }
    }
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test]
async fn tool_call_policy_rechecks_mrtr_and_stale_schema_retry() {
    use serde_json::json;

    for mrtr in [false, true] {
        let first_reply = if mrtr {
            MockReply::Result(json!({
                "resultType": "input_required",
                "inputRequests": {"roots": {"method": "roots/list", "params": {}}},
                "requestState": "opaque"
            }))
        } else {
            MockReply::Error(JsonRpcError::header_mismatch("stale header mapping"))
        };
        let mut replies = vec![MockReply::Result(final_discover_result()), first_reply];
        if !mrtr {
            replies.push(MockReply::Result(cacheable_tools_result("work")));
        }
        replies.push(MockReply::Result(json!({
            "resultType": "complete",
            "content": [{"type": "text", "text": "done"}]
        })));
        let transport = MockTransport::with_replies(replies);
        let outgoing = transport.outgoing.clone();
        let reviewed = Arc::new(Mutex::new(Vec::new()));
        let client = McpClient::builder()
            .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
            .with_roots(vec![Root::new("file:///project")])
            .tool_call_policy(RecordingToolCallPolicy {
                reviewed: reviewed.clone(),
                allow_count: 1,
            })
            .connect_simple(transport)
            .await
            .unwrap();
        client.discover("test-client", "1.0.0").await.unwrap();
        let result = client.call_tool("work", json!({"input": true})).await;

        assert_tool_call_denied(result, "work");
        let frames = outbound_tool_calls(&outgoing);
        assert_eq!(frames.len(), 1);
        let reviewed = reviewed.lock().unwrap();
        let [first, second] = reviewed.as_slice() else {
            panic!("expected two policy decisions: {reviewed:?}");
        };
        assert_eq!(frames[0]["params"], first.params);
        assert_eq!(first.generation, second.generation);
        assert_eq!(first.name, second.name);
        assert_eq!(first.arguments, second.arguments);
        if mrtr {
            assert_eq!(second.params["requestState"], "opaque");
            assert_eq!(
                second.params["inputResponses"],
                json!({"roots": {"roots": [{"uri": "file:///project"}]}})
            );
        } else {
            assert_eq!(first.params, second.params);
            assert!(outgoing.lock().unwrap().iter().any(|frame| {
                serde_json::from_str::<serde_json::Value>(frame).unwrap()["method"] == "tools/list"
            }));
        }
    }
}

/// #1174: a notification the transport fails to deliver must fail
/// `initialize()`. Reporting success left the handshake incomplete and a
/// strict server rejecting every subsequent request with -32600.
#[tokio::test]
async fn initialize_fails_when_initialized_notification_is_not_delivered() {
    let transport = MockTransport::with_responses(vec![mock_initialize_response()]);
    let outgoing = transport.outgoing.clone();
    // The initialize request succeeds before the connection closes during
    // the follow-up notification.
    *transport.notification_error.lock().unwrap() =
        Some(Error::Transport(msg::CONNECTION_CLOSED.into()));

    let client = McpClient::connect(transport).await.unwrap();
    let error = client
        .initialize("test-client", "1.0.0")
        .await
        .expect_err("undelivered notifications/initialized must fail initialize");

    assert_eq!(error.delivery(), Some(Delivery::Unknown));
    assert!(error.is_session_lost());
    assert_eq!(error.http_status(), None);
    assert!(
        error.to_string().contains("notifications/initialized"),
        "error should name the handshake step, got: {error}"
    );
    // The notification was attempted, not skipped.
    assert!(
        outgoing
            .lock()
            .unwrap()
            .iter()
            .any(|message| message.contains("notifications/initialized")),
        "the client must have tried to send the notification"
    );
    // The client must not consider itself initialized.
    assert!(!client.is_initialized());
}

#[tokio::test]
async fn initialize_preserves_session_expired_from_initialized_notification() {
    let transport = MockTransport::with_responses(vec![mock_initialize_response()]);
    *transport.notification_error.lock().unwrap() = Some(Error::SessionExpired);
    let client = McpClient::connect(transport).await.unwrap();

    let error = client.initialize("test-client", "1.0.0").await.unwrap_err();

    assert!(matches!(error, Error::SessionExpired), "{error:?}");
    assert!(!client.is_initialized());
}

#[tokio::test]
async fn notification_delivery_errors_reach_the_caller() {
    let transport = MockTransport::with_responses(vec![mock_initialize_response()]);
    let notification_error = transport.notification_error.clone();

    let client = McpClient::connect(transport).await.unwrap();
    client.initialize("test-client", "1.0.0").await.unwrap();

    // Healthy so far; now the transport starts dropping notifications.
    *notification_error.lock().unwrap() = Some(Error::Transport(msg::CONNECTION_CLOSED.into()));
    let error = client
        .notify("notifications/progress", &serde_json::json!({}))
        .await
        .expect_err("a dropped notification must surface as an error");
    assert_eq!(error.delivery(), Some(Delivery::Unknown));
    assert!(error.is_session_lost());
}

#[tokio::test]
async fn test_client_not_initialized() {
    let client = McpClient::connect(MockTransport::with_responses(vec![]))
        .await
        .unwrap();

    let result = client.list_tools().await;
    assert!(result.is_err());
    assert!(result.unwrap_err().to_string().contains("not initialized"));
}

#[tokio::test]
async fn test_client_initialize() {
    let client = McpClient::connect(MockTransport::with_responses(vec![
        mock_initialize_response(),
    ]))
    .await
    .unwrap();

    assert!(!client.is_initialized());

    let result = client.initialize("test-client", "1.0.0").await;
    assert!(result.is_ok());
    assert!(client.is_initialized());

    let server_info = client.server_info().await.unwrap();
    assert_eq!(server_info.server_info.name, "test-server");
}

fn mock_initialize_response_with_version(protocol_version: &str) -> serde_json::Value {
    serde_json::json!({
        "protocolVersion": protocol_version,
        "serverInfo": {
            "name": "test-server",
            "version": "1.0.0"
        },
        "capabilities": {
            "tools": {}
        }
    })
}

/// #1473: `initialize` must validate the version the server selected, not
/// just accept whatever comes back. A discover-lifecycle version here means
/// the server answered the legacy handshake with a version that removed it
/// -- accepting it would leave the client holding a session the server never
/// intends to service that way.
#[tokio::test]
async fn initialize_rejects_a_discover_lifecycle_version() {
    let transport =
        MockTransport::with_responses(vec![mock_initialize_response_with_version("2026-07-28")]);
    let client = McpClient::connect(transport).await.unwrap();

    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        client.initialize("test-client", "1.0.0"),
    )
    .await
    .expect("initialize must not hang");

    let error = outcome
        .expect_err("a discover-lifecycle version must not complete the initialize handshake");
    assert!(
        error.to_string().contains("2026-07-28"),
        "error should name the rejected version, got: {error}"
    );
    assert!(!client.is_initialized());
}

/// A server that selects 2025-06-18 completes the handshake: it is an
/// initialize-lifecycle version in the default client policy.
#[tokio::test]
async fn initialize_accepts_2025_06_18() {
    let transport =
        MockTransport::with_responses(vec![mock_initialize_response_with_version("2025-06-18")]);
    let client = McpClient::connect(transport).await.unwrap();

    let result = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        client.initialize("test-client", "1.0.0"),
    )
    .await
    .expect("initialize must not hang")
    .expect("a server-selected 2025-06-18 must complete initialize");

    assert_eq!(result.protocol_version, "2025-06-18");
    assert!(client.is_initialized());
}

/// Run `initialize` against a server that selects `version`, with the
/// client's version policy set to `support`.
async fn initialize_answered_with(
    version: &str,
    support: ProtocolSupport,
) -> (McpClient, Result<InitializeResult>) {
    let transport =
        MockTransport::with_responses(vec![mock_initialize_response_with_version(version)]);
    let client = McpClient::builder()
        .protocol_support(support)
        .connect_simple(transport)
        .await
        .unwrap();

    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        client.initialize("test-client", "1.0.0"),
    )
    .await
    .expect("initialize must not hang");
    (client, outcome)
}

/// #1544: many stdio servers still answer 2024-11-05. Every built-in
/// version policy accepts it.
#[tokio::test]
async fn initialize_accepts_2024_11_05_with_built_in_policies() {
    for support in [
        ProtocolSupport::default(),
        ProtocolSupport::compiled(),
        ProtocolSupport::stable(),
    ] {
        let (client, outcome) = initialize_answered_with("2024-11-05", support.clone()).await;
        let result = outcome.unwrap_or_else(|error| {
            panic!("2024-11-05 must complete initialize under {support:?}, got: {error}")
        });
        assert_eq!(result.protocol_version, "2024-11-05");
        assert!(client.is_initialized());
    }
}

/// 2024-11-05 follows 2025-03-26: a client narrowed away from the oldest
/// version this crate implements rejects it too.
#[tokio::test]
async fn initialize_rejects_2024_11_05_when_2025_03_26_is_excluded() {
    let support = ProtocolSupport::try_new(["2025-11-25", "2025-06-18"]).unwrap();
    let (client, outcome) = initialize_answered_with("2024-11-05", support).await;

    let error = outcome.expect_err("2024-11-05 must be rejected without 2025-03-26");
    assert!(
        error.to_string().contains("2024-11-05"),
        "error should name the rejected version, got: {error}"
    );
    assert!(!client.is_initialized());
}

/// Accepting 2024-11-05 does not open the check to other pre-2025 versions.
#[tokio::test]
async fn initialize_rejects_2024_10_07() {
    let (client, outcome) =
        initialize_answered_with("2024-10-07", ProtocolSupport::default()).await;

    let error = outcome.expect_err("2024-10-07 must not complete initialize");
    assert!(
        error.to_string().contains("2024-10-07"),
        "error should name the rejected version, got: {error}"
    );
    assert!(!client.is_initialized());
}

/// A version the client has never heard of is rejected the same way as a
/// known-but-wrong-lifecycle one: `initialize` has no basis for trusting it.
#[tokio::test]
async fn initialize_rejects_an_unknown_version() {
    let transport =
        MockTransport::with_responses(vec![mock_initialize_response_with_version("1999-01-01")]);
    let client = McpClient::connect(transport).await.unwrap();

    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        client.initialize("test-client", "1.0.0"),
    )
    .await
    .expect("initialize must not hang");

    let error = outcome.expect_err("an unrecognized protocol version must not complete initialize");
    assert!(
        error.to_string().contains("1999-01-01"),
        "error should name the rejected version, got: {error}"
    );
    assert!(!client.is_initialized());
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test]
async fn final_discover_injects_metadata_on_every_request() {
    let transport = MockTransport::with_responses(vec![
        serde_json::json!({
            "resultType": "complete",
            "supportedVersions": ["2026-07-28"],
            "capabilities": {}
        }),
        serde_json::json!({
            "resultType": "complete",
            "tools": [],
            "ttlMs": 0,
            "cacheScope": "private"
        }),
    ]);
    let outgoing = transport.outgoing.clone();
    let client = McpClient::builder()
        .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
        .with_elicitation()
        .connect_simple(transport)
        .await
        .unwrap();

    client.discover("test-client", "1.0.0").await.unwrap();
    client.list_tools().await.unwrap();
    assert_eq!(
        client.selected_protocol_version().await.as_deref(),
        Some("2026-07-28")
    );

    let messages: Vec<serde_json::Value> = outgoing
        .lock()
        .unwrap()
        .iter()
        .map(|message| serde_json::from_str(message).unwrap())
        .collect();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["method"], "server/discover");
    assert_eq!(messages[1]["method"], "tools/list");
    for message in messages {
        let meta = &message["params"]["_meta"];
        assert_eq!(
            meta["io.modelcontextprotocol/protocolVersion"],
            "2026-07-28"
        );
        assert_eq!(
            meta["io.modelcontextprotocol/clientInfo"]["name"],
            "test-client"
        );
        assert!(meta["io.modelcontextprotocol/clientCapabilities"].is_object());
        assert!(
            meta.get("io.modelcontextprotocol/logLevel").is_none(),
            "final clients must not opt into logging by default"
        );
    }
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
fn final_discover_result() -> serde_json::Value {
    serde_json::json!({
        "resultType": "complete",
        "supportedVersions": ["2026-07-28"],
        "capabilities": {},
        "ttlMs": 0,
        "cacheScope": "private"
    })
}

async fn check_directory_read_capability(handshake: serde_json::Value) {
    use crate::protocol::skills::{METHOD_RESOURCES_DIRECTORY_READ, SKILLS_EXTENSION_ID};
    use serde_json::json;

    for (extensions, expected) in [
        (None, false),
        (Some(json!({ SKILLS_EXTENSION_ID: {} })), false),
        (
            Some(json!({ SKILLS_EXTENSION_ID: { "directoryRead": false } })),
            false,
        ),
        (
            Some(json!({ SKILLS_EXTENSION_ID: { "directoryRead": "true" } })),
            false,
        ),
        (
            Some(json!({ SKILLS_EXTENSION_ID: { "directoryRead": true } })),
            true,
        ),
    ] {
        let mut handshake = handshake.clone();
        if let Some(extensions) = extensions {
            handshake["capabilities"]["extensions"] = extensions;
        }
        #[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
        let discover = handshake.get("supportedVersions").is_some();
        let transport = MockTransport::with_responses(vec![
            handshake,
            json!({
                "resultType": "complete",
                "resources": [],
                "nextCursor": "next-page",
                "ttlMs": 0,
                "cacheScope": "private"
            }),
        ]);
        let outgoing = transport.outgoing.clone();
        let client = McpClient::builder()
            .connect_simple(transport)
            .await
            .unwrap();
        #[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
        if discover {
            client.discover("test-client", "1.0.0").await.unwrap();
        } else {
            client.initialize("test-client", "1.0.0").await.unwrap();
        }
        #[cfg(not(any(feature = "protocol-2026-07-28", feature = "stateless")))]
        client.initialize("test-client", "1.0.0").await.unwrap();

        let before = outgoing.lock().unwrap().len();
        let result = client
            .read_resource_directory("skill://reports", Some("page".into()))
            .await;
        let outgoing = outgoing.lock().unwrap();
        if expected {
            assert_eq!(outgoing.len(), before + 1);
            let request: serde_json::Value = serde_json::from_str(&outgoing[before]).unwrap();
            assert_eq!(request["method"], METHOD_RESOURCES_DIRECTORY_READ);
            assert_eq!(request["params"]["uri"], "skill://reports");
            assert_eq!(request["params"]["cursor"], "page");
            assert_eq!(result.unwrap().next_cursor.as_deref(), Some("next-page"));
        } else {
            assert_eq!(
                outgoing.len(),
                before,
                "directory request reached transport"
            );
            assert!(matches!(result, Err(Error::JsonRpc(error)) if error.code == -32601));
        }
    }
}

#[tokio::test]
async fn directory_read_uses_initialize_capabilities() {
    check_directory_read_capability(mock_initialize_response()).await;
}

#[tokio::test]
async fn directory_read_rechecks_capabilities_after_session_recovery() {
    use crate::protocol::skills::{METHOD_RESOURCES_DIRECTORY_READ, SKILLS_EXTENSION_ID};
    use serde_json::json;

    let mut initial = mock_initialize_response();
    initial["capabilities"]["extensions"] =
        json!({ SKILLS_EXTENSION_ID: { "directoryRead": true } });
    let transport = MockTransport::with_replies(vec![
        MockReply::Result(initial),
        MockReply::Error(JsonRpcError::session_not_found()),
        MockReply::Result(mock_initialize_response()),
        MockReply::Result(json!({ "resources": [] })),
    ]);
    let outgoing = transport.outgoing.clone();
    let mut client = McpClient::builder()
        .connect_simple(transport)
        .await
        .unwrap();
    client.supports_session_recovery = true;
    client.initialize("test-client", "1.0.0").await.unwrap();

    let result = client
        .read_resource_directory("skill://reports", None)
        .await;
    assert!(matches!(result, Err(Error::JsonRpc(error)) if error.code == -32601));

    let methods: Vec<_> = outgoing
        .lock()
        .unwrap()
        .iter()
        .map(|message| {
            serde_json::from_str::<serde_json::Value>(message).unwrap()["method"].clone()
        })
        .collect();
    assert_eq!(
        methods,
        [
            "initialize",
            "notifications/initialized",
            METHOD_RESOURCES_DIRECTORY_READ,
            "initialize",
            "notifications/initialized",
        ]
    );
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test]
async fn directory_read_uses_discover_capabilities() {
    check_directory_read_capability(final_discover_result()).await;
}

/// #1473: a server that rejects `server/discover` with `-32022` and offers
/// only legacy `initialize`-lifecycle versions in `supported` has nothing
/// discover can retry with. Picking a legacy version there would leave the
/// client believing it's on the sessionless path while it never sends
/// `initialize` or the `notifications/initialized` handshake the server
/// actually expects.
#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test]
async fn discover_retry_fails_when_only_legacy_versions_are_mutual() {
    let error = JsonRpcError {
        code: -32022,
        message: "Unsupported protocol version".to_string(),
        data: Some(serde_json::json!({ "supported": ["2025-11-25"] })),
    };
    let transport = MockTransport::with_replies(vec![MockReply::Error(error)]);
    let client = McpClient::builder()
        .protocol_support(ProtocolSupport::default())
        .connect_simple(transport)
        .await
        .unwrap();

    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        client.discover("test-client", "1.0.0"),
    )
    .await
    .expect("discover must not hang waiting on a mismatched retry");

    let error = outcome.expect_err(
        "a server offering only legacy versions must fail discover, not retry into one",
    );
    assert!(
        error.to_string().contains("fall back to initialize"),
        "error should point the caller at the initialize fallback, got: {error}"
    );
    assert!(!client.is_initialized());
}

/// The counterpart to the above: when `supported` mixes a legacy version
/// with a discover-lifecycle one the client also enables, the retry must
/// still pick the discover-lifecycle version and succeed.
#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test]
async fn discover_retry_succeeds_with_a_mutual_discover_lifecycle_version() {
    let error = JsonRpcError {
        code: -32022,
        message: "Unsupported protocol version".to_string(),
        data: Some(serde_json::json!({ "supported": ["2025-11-25", "2026-07-28"] })),
    };
    let transport = MockTransport::with_replies(vec![
        MockReply::Error(error),
        MockReply::Result(final_discover_result()),
    ]);
    let outgoing = transport.outgoing.clone();
    let client = McpClient::builder()
        .protocol_support(ProtocolSupport::default())
        .connect_simple(transport)
        .await
        .unwrap();

    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        client.discover("test-client", "1.0.0"),
    )
    .await
    .expect("discover must not hang");

    outcome.expect("a mutual discover-lifecycle version must let the retry succeed");
    assert_eq!(
        client.selected_protocol_version().await.as_deref(),
        Some("2026-07-28")
    );

    let messages: Vec<serde_json::Value> = outgoing
        .lock()
        .unwrap()
        .iter()
        .map(|message| serde_json::from_str(message).unwrap())
        .collect();
    assert_eq!(
        messages.len(),
        2,
        "expected the original request plus exactly one retry"
    );
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test]
async fn final_request_log_level_seeds_typed_calls_and_preserves_explicit_overrides() {
    let transport = MockTransport::with_responses(vec![
        final_discover_result(),
        serde_json::json!({
            "resultType": "complete",
            "tools": [],
            "ttlMs": 0,
            "cacheScope": "private"
        }),
        serde_json::json!({
            "resultType": "complete",
            "content": [{"type": "text", "text": "done"}]
        }),
    ]);
    let outgoing = transport.outgoing.clone();
    let client = McpClient::builder()
        .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
        .request_log_level(LogLevel::Info)
        .connect_simple(transport)
        .await
        .unwrap();

    client.discover("test-client", "1.0.0").await.unwrap();
    client.list_tools().await.unwrap();
    let params = CallToolParams {
        name: "work".to_string(),
        arguments: serde_json::json!({}),
        input_responses: None,
        request_state: None,
        meta: Some(RequestMeta {
            log_level: Some(LogLevel::Warning),
            ..Default::default()
        }),
        task: None,
    };
    let _: CallToolResult = client.request("tools/call", &params).await.unwrap();
    client
        .notify("notifications/custom", &serde_json::json!({}))
        .await
        .unwrap();

    let messages: Vec<serde_json::Value> = outgoing
        .lock()
        .unwrap()
        .iter()
        .map(|message| serde_json::from_str(message).unwrap())
        .collect();
    assert_eq!(messages.len(), 4);
    assert_eq!(messages[0]["method"], "server/discover");
    assert_eq!(messages[1]["method"], "tools/list");
    assert_eq!(messages[2]["method"], "tools/call");
    assert_eq!(messages[3]["method"], "notifications/custom");
    for message in &messages[..2] {
        assert_eq!(
            message["params"]["_meta"]["io.modelcontextprotocol/logLevel"],
            "info"
        );
    }
    assert_eq!(
        messages[2]["params"]["_meta"]["io.modelcontextprotocol/logLevel"], "warning",
        "an explicit per-call threshold must override the client default"
    );
    assert!(
        messages[3]["params"]["_meta"]
            .get("io.modelcontextprotocol/logLevel")
            .is_none(),
        "request-only log metadata must not leak onto notifications"
    );
}

#[tokio::test]
async fn request_log_level_does_not_change_stable_wire() {
    let transport = MockTransport::with_responses(vec![
        mock_initialize_response(),
        serde_json::json!({
            "content": [{"type": "text", "text": "done"}]
        }),
    ]);
    let outgoing = transport.outgoing.clone();
    let client = McpClient::builder()
        .request_log_level(LogLevel::Info)
        .connect_simple(transport)
        .await
        .unwrap();

    client.initialize("test-client", "1.0.0").await.unwrap();
    client.set_request_log_level(Some(LogLevel::Warning)).await;
    client
        .call_tool("work", serde_json::json!({}))
        .await
        .unwrap();
    client
        .notify("notifications/custom", &serde_json::json!({}))
        .await
        .unwrap();

    let messages: Vec<serde_json::Value> = outgoing
        .lock()
        .unwrap()
        .iter()
        .map(|message| serde_json::from_str(message).unwrap())
        .collect();
    assert_eq!(messages.len(), 4);
    assert!(
        messages.iter().all(|message| message["params"]["_meta"]
            .get("io.modelcontextprotocol/logLevel")
            .is_none()),
        "a final-only request default must not alter stable traffic: {messages:?}"
    );
    assert!(
        messages[2]["params"].get("_meta").is_none(),
        "a stable typed call must retain its ordinary params shape"
    );
}

const TEST_TRACEPARENT: &str = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";

fn test_trace_context() -> crate::TraceContext {
    crate::TraceContext::parse(TEST_TRACEPARENT, Some("vendor=value")).unwrap()
}

fn sent_messages(outgoing: &Arc<Mutex<Vec<String>>>) -> Vec<serde_json::Value> {
    outgoing
        .lock()
        .unwrap()
        .iter()
        .map(|message| serde_json::from_str(message).unwrap())
        .collect()
}

#[tokio::test]
async fn trace_context_provider_marks_stable_requests_but_not_notifications() {
    let transport = MockTransport::with_responses(vec![
        mock_initialize_response(),
        serde_json::json!({}),
        serde_json::json!({"content": [{"type": "text", "text": "done"}]}),
    ]);
    let outgoing = transport.outgoing.clone();
    let client = McpClient::builder()
        .trace_context_provider(|| Some(test_trace_context()))
        .connect_simple(transport)
        .await
        .unwrap();

    client.initialize("test-client", "1.0.0").await.unwrap();
    // A request with no arguments still gets a `_meta` object to carry it.
    client.ping().await.unwrap();
    client
        .call_tool("work", serde_json::json!({}))
        .await
        .unwrap();
    client
        .notify("notifications/custom", &serde_json::json!({}))
        .await
        .unwrap();

    let messages = sent_messages(&outgoing);
    let methods: Vec<_> = messages
        .iter()
        .map(|message| message["method"].as_str().unwrap())
        .collect();
    assert_eq!(
        methods,
        [
            "initialize",
            "notifications/initialized",
            "ping",
            "tools/call",
            "notifications/custom"
        ]
    );
    for index in [0, 2, 3] {
        let meta = &messages[index]["params"]["_meta"];
        assert_eq!(meta["traceparent"], TEST_TRACEPARENT, "{}", messages[index]);
        assert_eq!(meta["tracestate"], "vendor=value", "{}", messages[index]);
    }
    for index in [1, 4] {
        assert!(
            messages[index]["params"].get("_meta").is_none(),
            "a notification must not carry trace context: {}",
            messages[index]
        );
    }
}

#[tokio::test]
async fn trace_context_without_tracestate_sends_only_traceparent() {
    let transport = MockTransport::with_responses(vec![serde_json::json!({})]);
    let outgoing = transport.outgoing.clone();
    let client = McpClient::builder()
        .trace_context_provider(|| crate::TraceContext::parse(TEST_TRACEPARENT, None))
        .connect_simple(transport)
        .await
        .unwrap();

    client.ping().await.unwrap();

    let meta = &sent_messages(&outgoing)[0]["params"]["_meta"];
    assert_eq!(meta["traceparent"], TEST_TRACEPARENT);
    assert!(meta.get("tracestate").is_none());
}

#[tokio::test]
async fn no_provider_or_no_context_sends_no_trace_keys() {
    for provider in [false, true] {
        let transport = MockTransport::with_responses(vec![
            mock_initialize_response(),
            serde_json::json!({"content": [{"type": "text", "text": "done"}]}),
        ]);
        let outgoing = transport.outgoing.clone();
        let mut builder = McpClient::builder();
        if provider {
            // A provider with nothing to report, such as outside any trace.
            builder = builder.trace_context_provider(|| None);
        }
        let client = builder.connect_simple(transport).await.unwrap();

        client.initialize("test-client", "1.0.0").await.unwrap();
        client
            .call_tool("work", serde_json::json!({}))
            .await
            .unwrap();

        for message in sent_messages(&outgoing) {
            assert!(
                message["params"]["_meta"].get("traceparent").is_none()
                    && message["params"]["_meta"].get("tracestate").is_none(),
                "provider={provider}: {message}"
            );
        }
        // The typed call keeps its ordinary params shape.
        assert!(sent_messages(&outgoing)[2]["params"].get("_meta").is_none());
    }
}

#[tokio::test]
async fn invalid_trace_context_is_never_sent() {
    // `TraceContext` has no unchecked constructor, so a provider that tries
    // to hand over a malformed value ends up with `None`.
    let transport = MockTransport::with_responses(vec![serde_json::json!({})]);
    let outgoing = transport.outgoing.clone();
    let client = McpClient::builder()
        .trace_context_provider(|| {
            crate::TraceContext::parse(
                "00-00000000000000000000000000000000-00f067aa0ba902b7-01",
                Some("vendor=value"),
            )
        })
        .connect_simple(transport)
        .await
        .unwrap();

    client.ping().await.unwrap();

    let message = &sent_messages(&outgoing)[0];
    assert!(message["params"]["_meta"].get("traceparent").is_none());
    assert!(message["params"]["_meta"].get("tracestate").is_none());
}

#[tokio::test]
async fn trace_context_does_not_overwrite_caller_meta() {
    let transport = MockTransport::with_responses(vec![
        serde_json::json!({"content": [{"type": "text", "text": "done"}]}),
        serde_json::json!({"content": [{"type": "text", "text": "done"}]}),
    ]);
    let outgoing = transport.outgoing.clone();
    let client = McpClient::builder()
        .trace_context_provider(|| Some(test_trace_context()))
        .connect_simple(transport)
        .await
        .unwrap();

    let caller_traceparent = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-00";
    let _: CallToolResult = client
        .request(
            "tools/call",
            &serde_json::json!({
                "name": "work",
                "arguments": {},
                "_meta": {"traceparent": caller_traceparent, "other": 1},
            }),
        )
        .await
        .unwrap();
    // Either key is enough: the provider's pair is not mixed with it.
    let _: CallToolResult = client
        .request(
            "tools/call",
            &serde_json::json!({
                "name": "work",
                "arguments": {},
                "_meta": {"tracestate": "caller=1"},
            }),
        )
        .await
        .unwrap();

    let messages = sent_messages(&outgoing);
    let meta = &messages[0]["params"]["_meta"];
    assert_eq!(meta["traceparent"], caller_traceparent);
    assert_eq!(meta["other"], 1);
    assert!(meta.get("tracestate").is_none(), "{meta}");
    let meta = &messages[1]["params"]["_meta"];
    assert_eq!(meta["tracestate"], "caller=1");
    assert!(meta.get("traceparent").is_none(), "{meta}");
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test]
async fn final_requests_carry_trace_context_beside_protocol_meta() {
    let transport = MockTransport::with_responses(vec![
        final_discover_result(),
        serde_json::json!({
            "resultType": "complete",
            "tools": [],
            "ttlMs": 0,
            "cacheScope": "private"
        }),
        serde_json::json!({
            "resultType": "complete",
            "content": [{"type": "text", "text": "done"}]
        }),
    ]);
    let outgoing = transport.outgoing.clone();
    let client = McpClient::builder()
        .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
        .trace_context_provider(|| Some(test_trace_context()))
        .connect_simple(transport)
        .await
        .unwrap();

    client.discover("test-client", "1.0.0").await.unwrap();
    client.list_tools().await.unwrap();
    let caller_traceparent = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-00";
    let _: CallToolResult = client
        .request(
            "tools/call",
            &serde_json::json!({
                "name": "work",
                "arguments": {},
                "_meta": {"traceparent": caller_traceparent},
            }),
        )
        .await
        .unwrap();

    let messages = sent_messages(&outgoing);
    assert_eq!(messages.len(), 3);
    for message in &messages {
        let meta = &message["params"]["_meta"];
        assert_eq!(
            meta["io.modelcontextprotocol/protocolVersion"], "2026-07-28",
            "{message}"
        );
    }
    for message in &messages[..2] {
        let meta = &message["params"]["_meta"];
        assert_eq!(meta["traceparent"], TEST_TRACEPARENT, "{message}");
        assert_eq!(meta["tracestate"], "vendor=value", "{message}");
    }
    assert_eq!(
        messages[2]["params"]["_meta"]["traceparent"], caller_traceparent,
        "a caller-set traceparent must win on the final protocol too"
    );
    assert!(messages[2]["params"]["_meta"].get("tracestate").is_none());
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test]
async fn final_subscription_listen_carries_trace_context() {
    let transport = SubscriptionTestTransport::new();
    let outgoing = transport.outgoing.clone();
    let client = McpClient::builder()
        .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
        .trace_context_provider(|| Some(test_trace_context()))
        .connect_simple(transport)
        .await
        .unwrap();
    client.discover("test-client", "1.0.0").await.unwrap();

    let handle = client
        .listen_subscriptions(SubscriptionFilter {
            prompts_list_changed: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
    drop(handle);

    let messages = sent_messages(&outgoing);
    let listen = messages
        .iter()
        .find(|message| message["method"] == "subscriptions/listen")
        .expect("subscriptions/listen was sent");
    assert_eq!(listen["params"]["_meta"]["traceparent"], TEST_TRACEPARENT);
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
struct SubscriptionTestTransport {
    incoming_tx: mpsc::Sender<String>,
    incoming_rx: mpsc::Receiver<String>,
    outgoing: Arc<Mutex<Vec<String>>>,
    connected: Arc<AtomicBool>,
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
impl SubscriptionTestTransport {
    fn new() -> Self {
        let (incoming_tx, incoming_rx) = mpsc::channel(32);
        Self {
            incoming_tx,
            incoming_rx,
            outgoing: Arc::new(Mutex::new(Vec::new())),
            connected: Arc::new(AtomicBool::new(true)),
        }
    }
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[async_trait]
impl ClientTransport for SubscriptionTestTransport {
    async fn send(&mut self, message: &str) -> Result<()> {
        self.outgoing.lock().unwrap().push(message.to_string());
        let value: serde_json::Value =
            serde_json::from_str(message).map_err(|error| Error::Transport(error.to_string()))?;
        let Some(id) = value.get("id").cloned() else {
            return Ok(());
        };
        match value
            .get("method")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
        {
            "server/discover" => {
                self.incoming_tx
                    .send(
                        serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": final_discover_result()
                        })
                        .to_string(),
                    )
                    .await
                    .map_err(|_| Error::Transport("test channel closed".to_string()))?;
            }
            "subscriptions/listen" => {
                let notifications = value["params"]["notifications"].clone();
                self.incoming_tx
                    .send(
                        serde_json::json!({
                            "jsonrpc": "2.0",
                            "method": notifications::SUBSCRIPTIONS_ACKNOWLEDGED,
                            "params": {
                                "_meta": {
                                    "io.modelcontextprotocol/subscriptionId": id
                                },
                                "notifications": notifications
                            }
                        })
                        .to_string(),
                    )
                    .await
                    .map_err(|_| Error::Transport("test channel closed".to_string()))?;

                if value["params"]["notifications"]["promptsListChanged"]
                    == serde_json::Value::Bool(true)
                {
                    self.incoming_tx
                        .send(
                            serde_json::json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "resultType": "complete",
                                    "_meta": {
                                        "io.modelcontextprotocol/subscriptionId": id
                                    }
                                }
                            })
                            .to_string(),
                        )
                        .await
                        .map_err(|_| Error::Transport("test channel closed".to_string()))?;
                } else {
                    self.incoming_tx
                        .send(
                            serde_json::json!({
                                "jsonrpc": "2.0",
                                "method": notifications::TOOLS_LIST_CHANGED,
                                "params": {
                                    "_meta": {
                                        "io.modelcontextprotocol/subscriptionId": id
                                    }
                                }
                            })
                            .to_string(),
                        )
                        .await
                        .map_err(|_| Error::Transport("test channel closed".to_string()))?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    async fn recv(&mut self) -> Result<Option<String>> {
        Ok(self.incoming_rx.recv().await)
    }

    fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }

    async fn close(&mut self) -> Result<()> {
        self.connected.store(false, Ordering::Release);
        Ok(())
    }
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test]
async fn final_subscriptions_correlate_and_cancel_over_message_transport() {
    let transport = SubscriptionTestTransport::new();
    let outgoing = transport.outgoing.clone();
    let incoming = transport.incoming_tx.clone();
    let received = Arc::new(Mutex::new(Vec::new()));

    struct RecordingHandler(Arc<Mutex<Vec<ServerNotification>>>);

    #[async_trait]
    impl ClientHandler for RecordingHandler {
        async fn on_notification(&self, notification: ServerNotification) {
            self.0.lock().unwrap().push(notification);
        }
    }

    let client = McpClient::builder()
        .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
        .request_log_level(LogLevel::Info)
        .connect(transport, RecordingHandler(received.clone()))
        .await
        .unwrap();
    client.discover("test-client", "1.0.0").await.unwrap();

    let requested = SubscriptionFilter {
        tools_list_changed: Some(true),
        ..Default::default()
    };
    let mut first = client
        .listen_subscriptions(requested.clone())
        .await
        .unwrap();
    let mut second = client.listen_subscriptions(requested).await.unwrap();
    assert_ne!(first.id(), second.id());
    assert_eq!(
        first.acknowledged().await.unwrap().tools_list_changed,
        Some(true)
    );
    assert_eq!(
        second.acknowledged().await.unwrap().tools_list_changed,
        Some(true)
    );
    let listen_messages: Vec<serde_json::Value> = outgoing
        .lock()
        .unwrap()
        .iter()
        .map(|message| serde_json::from_str(message).unwrap())
        .filter(|message: &serde_json::Value| message["method"] == "subscriptions/listen")
        .collect();
    assert_eq!(listen_messages.len(), 2);
    for message in listen_messages {
        assert_eq!(
            message["params"]["_meta"]["io.modelcontextprotocol/logLevel"],
            "info"
        );
    }

    for _ in 0..100 {
        if received
            .lock()
            .unwrap()
            .iter()
            .filter(|notification| {
                matches!(
                    notification,
                    ServerNotification::Subscription {
                        notification,
                        ..
                    } if matches!(notification.as_ref(), ServerNotification::ToolsListChanged)
                )
            })
            .count()
            == 2
        {
            break;
        }
        tokio::task::yield_now().await;
    }
    let subscription_ids: Vec<RequestId> = received
        .lock()
        .unwrap()
        .iter()
        .filter_map(|notification| match notification {
            ServerNotification::Subscription {
                subscription_id,
                notification,
            } if matches!(notification.as_ref(), ServerNotification::ToolsListChanged) => {
                Some(subscription_id.clone())
            }
            _ => None,
        })
        .collect();
    assert_eq!(subscription_ids, [first.id().clone(), second.id().clone()]);

    incoming
        .send(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": notifications::CANCELLED,
                "params": {
                    "requestId": 999,
                    "reason": "not a subscription"
                }
            })
            .to_string(),
        )
        .await
        .unwrap();
    tokio::task::yield_now().await;
    assert!(
        !received.lock().unwrap().iter().any(|notification| matches!(
            notification,
            ServerNotification::SubscriptionCancelled { subscription_id, .. }
                if subscription_id == &RequestId::Number(999)
        ))
    );

    let first_id = first.id().clone();
    let second_id = second.id().clone();
    first.cancel().await.unwrap();
    second.cancel().await.unwrap();
    let cancellation_ids: Vec<RequestId> = outgoing
        .lock()
        .unwrap()
        .iter()
        .filter_map(|message| {
            let value: serde_json::Value = serde_json::from_str(message).unwrap();
            (value["method"] == notifications::CANCELLED)
                .then(|| serde_json::from_value(value["params"]["requestId"].clone()).unwrap())
        })
        .collect();
    assert_eq!(cancellation_ids, [first_id, second_id]);
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test]
async fn final_subscription_observes_graceful_completion() {
    let client = McpClient::builder()
        .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
        .connect_simple(SubscriptionTestTransport::new())
        .await
        .unwrap();
    client.discover("test-client", "1.0.0").await.unwrap();

    let mut handle = client
        .listen_subscriptions(SubscriptionFilter {
            prompts_list_changed: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        handle.acknowledged().await.unwrap().prompts_list_changed,
        Some(true)
    );
    let expected_id = handle.id().clone();
    let result = handle.wait().await.unwrap();
    assert!(result.result_type.is_complete());
    assert_eq!(result.meta.subscription_id, expected_id);
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test]
async fn final_subscription_accepts_server_cancellation_only_for_active_listen() {
    let transport = SubscriptionTestTransport::new();
    let incoming = transport.incoming_tx.clone();
    let client = McpClient::builder()
        .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
        .connect_simple(transport)
        .await
        .unwrap();
    client.discover("test-client", "1.0.0").await.unwrap();

    let mut handle = client
        .listen_subscriptions(SubscriptionFilter {
            tools_list_changed: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
    handle.acknowledged().await.unwrap();
    let id = handle.id().clone();
    incoming
        .send(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": notifications::CANCELLED,
                "params": {
                    "requestId": id,
                    "reason": "server shutdown"
                }
            })
            .to_string(),
        )
        .await
        .unwrap();

    let error = handle.wait().await.unwrap_err();
    assert!(
        error
            .to_string()
            .contains("subscription cancelled by server: server shutdown")
    );
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
fn cacheable_tools_result(name: &str) -> serde_json::Value {
    serde_json::json!({
        "resultType": "complete",
        "tools": [{
            "name": name,
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }],
        "ttlMs": 60_000,
        "cacheScope": "private"
    })
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test]
async fn final_cache_serves_a_fresh_list_without_a_round_trip() {
    let transport = MockTransport::with_responses(vec![
        final_discover_result(),
        cacheable_tools_result("cached"),
    ]);
    let outgoing = transport.outgoing.clone();
    let client = McpClient::builder()
        .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
        .connect_simple(transport)
        .await
        .unwrap();
    client.discover("test-client", "1.0.0").await.unwrap();

    let first = client.list_tools().await.unwrap();
    let second = client.list_tools().await.unwrap();

    assert_eq!(first.tools[0].name, "cached");
    assert_eq!(second.tools[0].name, "cached");
    assert_eq!(outgoing.lock().unwrap().len(), 2);
    assert_eq!(client.response_cache_len().await, 1);
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test]
async fn disabling_final_cache_forces_each_list_request() {
    let transport = MockTransport::with_responses(vec![
        final_discover_result(),
        cacheable_tools_result("first"),
        cacheable_tools_result("second"),
    ]);
    let outgoing = transport.outgoing.clone();
    let client = McpClient::builder()
        .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
        .disable_response_cache()
        .connect_simple(transport)
        .await
        .unwrap();
    client.discover("test-client", "1.0.0").await.unwrap();

    assert_eq!(client.list_tools().await.unwrap().tools[0].name, "first");
    assert_eq!(client.list_tools().await.unwrap().tools[0].name, "second");
    assert_eq!(outgoing.lock().unwrap().len(), 3);
    assert_eq!(client.response_cache_len().await, 0);
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test]
async fn list_changed_notification_invalidates_a_fresh_entry() {
    let transport = MockTransport::with_responses(vec![
        final_discover_result(),
        cacheable_tools_result("first"),
        cacheable_tools_result("second"),
    ]);
    let incoming = transport.incoming_tx.clone();
    let outgoing = transport.outgoing.clone();
    let notification_seen = Arc::new(AtomicBool::new(false));
    let handler = NotificationHandler::new().on_tools_changed({
        let notification_seen = notification_seen.clone();
        move || notification_seen.store(true, Ordering::Release)
    });
    let client = McpClient::builder()
        .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
        .connect(transport, handler)
        .await
        .unwrap();
    client.discover("test-client", "1.0.0").await.unwrap();
    assert_eq!(client.list_tools().await.unwrap().tools[0].name, "first");

    incoming
        .send(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": notifications::TOOLS_LIST_CHANGED,
                "params": {}
            })
            .to_string(),
        )
        .await
        .unwrap();
    for _ in 0..100 {
        if notification_seen.load(Ordering::Acquire) {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(notification_seen.load(Ordering::Acquire));

    assert_eq!(client.list_tools().await.unwrap().tools[0].name, "second");
    assert_eq!(outgoing.lock().unwrap().len(), 3);
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test]
async fn rotating_private_partition_refetches_resource() {
    let resource_result = |text: &str| {
        serde_json::json!({
            "resultType": "complete",
            "contents": [{
                "uri": "config://app",
                "text": text
            }],
            "ttlMs": 60_000,
            "cacheScope": "private"
        })
    };
    let transport = MockTransport::with_responses(vec![
        final_discover_result(),
        resource_result("principal-a"),
        resource_result("principal-b"),
    ]);
    let outgoing = transport.outgoing.clone();
    let client = McpClient::builder()
        .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
        .response_cache(ClientCacheConfig::default().with_partition("principal-a"))
        .connect_simple(transport)
        .await
        .unwrap();
    client.discover("test-client", "1.0.0").await.unwrap();

    assert_eq!(
        client
            .read_resource("config://app")
            .await
            .unwrap()
            .first_text(),
        Some("principal-a")
    );
    client.set_cache_partition("principal-b").await;
    assert_eq!(
        client
            .read_resource("config://app")
            .await
            .unwrap()
            .first_text(),
        Some("principal-b")
    );
    assert_eq!(outgoing.lock().unwrap().len(), 3);
}

/// Fail a paused-clock test that stops making progress. Paused time
/// auto-advances once every task is idle, so a hang trips this immediately.
/// Each test body advances the clock by far less than this bound.
#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
async fn bounded<F: std::future::Future>(future: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(7 * 24 * 60 * 60), future)
        .await
        .expect("test exceeded its time bound")
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
async fn final_cache_client(transport: MockTransport, config: ClientCacheConfig) -> McpClient {
    let client = McpClient::builder()
        .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
        .response_cache(config)
        .connect_simple(transport)
        .await
        .unwrap();
    client.discover("test-client", "1.0.0").await.unwrap();
    client
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
fn refresh_failure() -> MockReply {
    MockReply::Error(JsonRpcError::internal_error("refresh failed"))
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
fn tools_result_without_hints(name: &str) -> serde_json::Value {
    let mut result = cacheable_tools_result(name);
    let fields = result.as_object_mut().unwrap();
    fields.remove("ttlMs");
    fields.remove("cacheScope");
    result
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test(start_paused = true)]
async fn cached_list_reports_remaining_ttl_across_repeated_reads() {
    bounded(async {
        let transport = MockTransport::with_responses(vec![
            final_discover_result(),
            cacheable_tools_result("cached"),
        ]);
        let outgoing = transport.outgoing.clone();
        let client = final_cache_client(transport, ClientCacheConfig::default()).await;

        assert_eq!(client.list_tools().await.unwrap().ttl_ms, Some(60_000));

        tokio::time::advance(Duration::from_secs(50)).await;
        assert_eq!(client.list_tools().await.unwrap().ttl_ms, Some(10_000));
        assert_eq!(client.list_tools().await.unwrap().ttl_ms, Some(10_000));

        tokio::time::advance(Duration::from_secs(5)).await;
        assert_eq!(client.list_tools().await.unwrap().ttl_ms, Some(5_000));

        assert_eq!(outgoing.lock().unwrap().len(), 2);
    })
    .await;
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test(start_paused = true)]
async fn stale_list_fallback_reports_zero_ttl() {
    bounded(async {
        let transport = MockTransport::with_replies(vec![
            MockReply::Result(final_discover_result()),
            MockReply::Result(cacheable_tools_result("cached")),
            refresh_failure(),
        ]);
        let client = final_cache_client(
            transport,
            ClientCacheConfig::default().with_serve_stale_on_error(true),
        )
        .await;
        client.list_tools().await.unwrap();

        tokio::time::advance(Duration::from_secs(61)).await;
        let stale = client.list_tools().await.unwrap();
        assert_eq!(stale.tools[0].name, "cached");
        assert_eq!(stale.ttl_ms, Some(0));
    })
    .await;
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test(start_paused = true)]
async fn cached_read_reports_remaining_ttl_and_zero_when_stale() {
    bounded(async {
        let transport = MockTransport::with_replies(vec![
            MockReply::Result(final_discover_result()),
            MockReply::Result(serde_json::json!({
                "resultType": "complete",
                "contents": [{ "uri": "config://app", "text": "value" }],
                "ttlMs": 30_000,
                "cacheScope": "private"
            })),
            refresh_failure(),
        ]);
        let client = final_cache_client(
            transport,
            ClientCacheConfig::default().with_serve_stale_on_error(true),
        )
        .await;
        let read = || client.read_resource("config://app");

        assert_eq!(read().await.unwrap().ttl_ms, Some(30_000));
        tokio::time::advance(Duration::from_secs(20)).await;
        assert_eq!(read().await.unwrap().ttl_ms, Some(10_000));
        assert_eq!(read().await.unwrap().ttl_ms, Some(10_000));

        tokio::time::advance(Duration::from_secs(11)).await;
        let stale = read().await.unwrap();
        assert_eq!(stale.first_text(), Some("value"));
        assert_eq!(stale.ttl_ms, Some(0));
    })
    .await;
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test(start_paused = true)]
async fn cached_discover_reports_remaining_ttl_and_zero_when_stale() {
    bounded(async {
        let mut discover = final_discover_result();
        discover["ttlMs"] = serde_json::json!(30_000);
        let transport =
            MockTransport::with_replies(vec![MockReply::Result(discover), refresh_failure()]);
        let outgoing = transport.outgoing.clone();
        let client = McpClient::builder()
            .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
            .response_cache(ClientCacheConfig::default().with_serve_stale_on_error(true))
            .connect_simple(transport)
            .await
            .unwrap();

        let first = client.discover("test-client", "1.0.0").await.unwrap();
        assert_eq!(first.ttl_ms, Some(30_000));

        tokio::time::advance(Duration::from_secs(20)).await;
        let cached = client.discover("test-client", "1.0.0").await.unwrap();
        assert_eq!(cached.ttl_ms, Some(10_000));
        assert_eq!(outgoing.lock().unwrap().len(), 1);

        tokio::time::advance(Duration::from_secs(11)).await;
        let stale = client.discover("test-client", "1.0.0").await.unwrap();
        assert_eq!(stale.ttl_ms, Some(0));
        assert_eq!(outgoing.lock().unwrap().len(), 2);
    })
    .await;
}

/// A refresh the server answered with a rejection returns that rejection,
/// even with stale fallback enabled: serving the expired list would turn a
/// definitive error into apparent success (#1723).
#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test(start_paused = true)]
async fn stale_list_is_not_served_over_an_authoritative_error() {
    let unauthorized = JsonRpcError::connection_closed("HTTP 401 Unauthorized")
        .with_data(serde_json::json!({ "httpStatus": 401 }));
    for rejection in [
        JsonRpcError::invalid_params("bad cursor"),
        JsonRpcError::method_not_found("tools/list"),
        unauthorized,
    ] {
        bounded(async {
            let transport = MockTransport::with_replies(vec![
                MockReply::Result(final_discover_result()),
                MockReply::Result(cacheable_tools_result("cached")),
                MockReply::Error(rejection.clone()),
            ]);
            let client = final_cache_client(
                transport,
                ClientCacheConfig::default().with_serve_stale_on_error(true),
            )
            .await;
            client.list_tools().await.unwrap();

            tokio::time::advance(Duration::from_secs(61)).await;
            match client.list_tools().await {
                Err(Error::JsonRpc(error)) => assert_eq!(error.code, rejection.code),
                other => panic!("expected {rejection:?}, got {other:?}"),
            }
        })
        .await;
    }
}

/// An expired resource read refreshed into "resource not found" returns the
/// error, not the stale contents (#1723).
#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test(start_paused = true)]
async fn stale_read_is_not_served_over_resource_not_found() {
    bounded(async {
        let transport = MockTransport::with_replies(vec![
            MockReply::Result(final_discover_result()),
            MockReply::Result(serde_json::json!({
                "resultType": "complete",
                "contents": [{ "uri": "config://app", "text": "value" }],
                "ttlMs": 30_000,
                "cacheScope": "private"
            })),
            MockReply::Error(JsonRpcError::resource_not_found("config://app")),
        ]);
        let client = final_cache_client(
            transport,
            ClientCacheConfig::default().with_serve_stale_on_error(true),
        )
        .await;
        client.read_resource("config://app").await.unwrap();

        tokio::time::advance(Duration::from_secs(31)).await;
        match client.read_resource("config://app").await {
            Err(Error::JsonRpc(error)) => assert_eq!(error.code, -32602),
            other => panic!("expected resource not found, got {other:?}"),
        }
    })
    .await;
}

/// A transient failure the HTTP transport reports as a JSON-RPC error (a 503
/// with no JSON-RPC body) still serves the stale entry, reporting a TTL of
/// zero.
#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test(start_paused = true)]
async fn stale_read_is_served_over_a_transient_http_failure() {
    bounded(async {
        let transport = MockTransport::with_replies(vec![
            MockReply::Result(final_discover_result()),
            MockReply::Result(serde_json::json!({
                "resultType": "complete",
                "contents": [{ "uri": "config://app", "text": "value" }],
                "ttlMs": 30_000,
                "cacheScope": "private"
            })),
            MockReply::Error(
                JsonRpcError::connection_closed("HTTP 503 Service Unavailable")
                    .with_data(serde_json::json!({ "httpStatus": 503 })),
            ),
        ]);
        let client = final_cache_client(
            transport,
            ClientCacheConfig::default().with_serve_stale_on_error(true),
        )
        .await;
        client.read_resource("config://app").await.unwrap();

        tokio::time::advance(Duration::from_secs(31)).await;
        let stale = client.read_resource("config://app").await.unwrap();
        assert_eq!(stale.first_text(), Some("value"));
        assert_eq!(stale.ttl_ms, Some(0));
    })
    .await;
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test(start_paused = true)]
async fn cached_ttl_honors_max_ttl_clamp() {
    bounded(async {
        let transport = MockTransport::with_replies(vec![
            MockReply::Result(final_discover_result()),
            MockReply::Result(cacheable_tools_result("cached")),
            refresh_failure(),
        ]);
        let client = final_cache_client(
            transport,
            ClientCacheConfig::default()
                .with_max_ttl(Duration::from_secs(10))
                .with_serve_stale_on_error(true),
        )
        .await;

        // The response from the network carries the server's own hint.
        assert_eq!(client.list_tools().await.unwrap().ttl_ms, Some(60_000));
        assert_eq!(client.list_tools().await.unwrap().ttl_ms, Some(10_000));

        tokio::time::advance(Duration::from_secs(4)).await;
        assert_eq!(client.list_tools().await.unwrap().ttl_ms, Some(6_000));
        assert_eq!(client.list_tools().await.unwrap().ttl_ms, Some(6_000));

        tokio::time::advance(Duration::from_secs(7)).await;
        assert_eq!(client.list_tools().await.unwrap().ttl_ms, Some(0));
    })
    .await;
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test(start_paused = true)]
async fn zero_ttl_hint_is_reported_and_never_cached() {
    bounded(async {
        let mut zero = cacheable_tools_result("zero");
        zero["ttlMs"] = serde_json::json!(0);
        let transport =
            MockTransport::with_responses(vec![final_discover_result(), zero.clone(), zero]);
        let outgoing = transport.outgoing.clone();
        let client = final_cache_client(transport, ClientCacheConfig::default()).await;

        assert_eq!(client.list_tools().await.unwrap().ttl_ms, Some(0));
        assert_eq!(client.list_tools().await.unwrap().ttl_ms, Some(0));
        assert_eq!(outgoing.lock().unwrap().len(), 3);
        assert_eq!(client.response_cache_len().await, 0);
    })
    .await;
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test(start_paused = true)]
async fn missing_ttl_stays_missing_under_default_ttl() {
    bounded(async {
        let transport = MockTransport::with_replies(vec![
            MockReply::Result(final_discover_result()),
            MockReply::Result(tools_result_without_hints("local")),
            refresh_failure(),
        ]);
        let outgoing = transport.outgoing.clone();
        let client = final_cache_client(
            transport,
            ClientCacheConfig::default()
                .with_default_ttl(Duration::from_secs(30))
                .with_serve_stale_on_error(true),
        )
        .await;

        assert_eq!(client.list_tools().await.unwrap().ttl_ms, None);

        tokio::time::advance(Duration::from_secs(10)).await;
        assert_eq!(client.list_tools().await.unwrap().ttl_ms, None);
        assert_eq!(outgoing.lock().unwrap().len(), 2);

        tokio::time::advance(Duration::from_secs(21)).await;
        let stale = client.list_tools().await.unwrap();
        assert_eq!(stale.tools[0].name, "local");
        assert_eq!(stale.ttl_ms, None);
        assert_eq!(outgoing.lock().unwrap().len(), 3);
    })
    .await;
}

/// One `tools/list` page. `next` links to the following page.
#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
fn tools_page(
    name: &str,
    next: Option<&str>,
    ttl_ms: Option<u64>,
    scope: Option<&str>,
) -> serde_json::Value {
    let mut page = tools_result_without_hints(name);
    if let Some(next) = next {
        page["nextCursor"] = next.into();
    }
    if let Some(ttl_ms) = ttl_ms {
        page["ttlMs"] = ttl_ms.into();
    }
    if let Some(scope) = scope {
        page["cacheScope"] = scope.into();
    }
    page
}

/// Combine `pages`, given as (ttlMs, cacheScope) pairs, through the client.
#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
async fn aggregate_hints_of(
    pages: &[(Option<u64>, Option<&str>)],
) -> (Option<u64>, Option<CacheScope>) {
    let mut replies = vec![final_discover_result()];
    for (index, (ttl_ms, scope)) in pages.iter().enumerate() {
        let name = format!("tool-{index}");
        let next = (index + 1 < pages.len()).then(|| format!("cursor-{index}"));
        replies.push(tools_page(&name, next.as_deref(), *ttl_ms, *scope));
    }
    let transport = MockTransport::with_responses(replies);
    let client = final_cache_client(transport, ClientCacheConfig::default()).await;
    let listed = client.list_all_tools_with_cache_hints().await.unwrap();
    assert_eq!(listed.items.len(), pages.len());
    (listed.ttl_ms, listed.cache_scope)
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test(start_paused = true)]
async fn aggregate_uses_the_smallest_ttl_of_differing_pages() {
    bounded(async {
        let pages = [
            (Some(60_000), Some("public")),
            (Some(30_000), Some("public")),
            (Some(90_000), Some("public")),
        ];
        assert_eq!(
            aggregate_hints_of(&pages).await,
            (Some(30_000), Some(CacheScope::Public))
        );
    })
    .await;
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test(start_paused = true)]
async fn aggregate_subtracts_time_spent_paginating() {
    bounded(async {
        let transport = MockTransport::with_replies(vec![
            MockReply::Result(final_discover_result()),
            MockReply::Result(tools_page("a", Some("1"), Some(60_000), Some("public"))),
            MockReply::Delayed(
                Duration::from_secs(20),
                tools_page("b", Some("2"), Some(120_000), Some("public")),
            ),
            MockReply::Delayed(
                Duration::from_secs(30),
                tools_page("c", None, Some(300_000), Some("public")),
            ),
        ]);
        let client = final_cache_client(transport, ClientCacheConfig::default()).await;

        let listed = client.list_all_tools_with_cache_hints().await.unwrap();

        assert_eq!(listed.items.len(), 3);
        // Page one expires at 60s and pagination ended at 50s. The smallest
        // original TTL alone would report 60s.
        assert_eq!(listed.ttl_ms, Some(10_000));
    })
    .await;
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test(start_paused = true)]
async fn aggregate_reports_zero_when_the_first_page_expired_during_pagination() {
    bounded(async {
        let transport = MockTransport::with_replies(vec![
            MockReply::Result(final_discover_result()),
            MockReply::Result(tools_page("a", Some("1"), Some(1_000), Some("public"))),
            MockReply::Delayed(
                Duration::from_secs(5),
                tools_page("b", None, Some(60_000), Some("public")),
            ),
        ]);
        let client = final_cache_client(transport, ClientCacheConfig::default()).await;

        let listed = client.list_all_tools_with_cache_hints().await.unwrap();

        assert_eq!(listed.items.len(), 2);
        assert_eq!(listed.ttl_ms, Some(0));
    })
    .await;
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test(start_paused = true)]
async fn aggregate_is_public_only_when_every_page_is_public() {
    bounded(async {
        let scopes = |first, second| [(Some(60_000), first), (Some(60_000), second)];
        let cases = [
            (Some("public"), Some("public"), CacheScope::Public),
            (Some("public"), Some("private"), CacheScope::Private),
            (Some("private"), Some("public"), CacheScope::Private),
            (Some("private"), Some("private"), CacheScope::Private),
        ];
        for (first, second, expected) in cases {
            assert_eq!(
                aggregate_hints_of(&scopes(first, second)).await.1,
                Some(expected),
                "{first:?}, {second:?}"
            );
        }
    })
    .await;
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test(start_paused = true)]
async fn aggregate_handles_missing_hints_conservatively() {
    bounded(async {
        // Some pages omit a hint: each kind of hint falls back on its own.
        assert_eq!(
            aggregate_hints_of(&[(Some(60_000), Some("public")), (None, None)]).await,
            (Some(0), Some(CacheScope::Private))
        );
        assert_eq!(
            aggregate_hints_of(&[(None, Some("public")), (Some(60_000), Some("public"))]).await,
            (Some(0), Some(CacheScope::Public))
        );
        assert_eq!(
            aggregate_hints_of(&[(Some(60_000), None), (Some(60_000), Some("public"))]).await,
            (Some(60_000), Some(CacheScope::Private))
        );
        // Every page omits a hint: missing hints stay missing.
        assert_eq!(
            aggregate_hints_of(&[(None, None), (None, None)]).await,
            (None, None)
        );
    })
    .await;
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test(start_paused = true)]
async fn aggregate_uses_remaining_ttl_of_cached_pages() {
    bounded(async {
        let transport = MockTransport::with_responses(vec![
            final_discover_result(),
            tools_page("a", Some("1"), Some(8_000), Some("public")),
            tools_page("b", None, Some(5_000), Some("public")),
            tools_page("b", None, Some(5_000), Some("public")),
        ]);
        let outgoing = transport.outgoing.clone();
        let client = final_cache_client(transport, ClientCacheConfig::default()).await;

        let first = client.list_all_tools_with_cache_hints().await.unwrap();
        assert_eq!(first.ttl_ms, Some(5_000));
        assert_eq!(outgoing.lock().unwrap().len(), 3);

        // Both pages are still cached, so neither is fetched again.
        tokio::time::advance(Duration::from_secs(2)).await;
        let cached = client.list_all_tools_with_cache_hints().await.unwrap();
        assert_eq!(cached.items.len(), 2);
        assert_eq!(cached.ttl_ms, Some(3_000));
        assert_eq!(cached.cache_scope, Some(CacheScope::Public));
        assert_eq!(outgoing.lock().unwrap().len(), 3);

        // Page two is refetched with a new 5s lifetime, and the cached page
        // one, with 2s left, sets the bound.
        tokio::time::advance(Duration::from_secs(4)).await;
        let refreshed = client.list_all_tools_with_cache_hints().await.unwrap();
        assert_eq!(refreshed.ttl_ms, Some(2_000));
        assert_eq!(outgoing.lock().unwrap().len(), 4);
    })
    .await;
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test(start_paused = true)]
async fn aggregate_caps_server_pages_at_max_ttl() {
    bounded(async {
        let transport = MockTransport::with_responses(vec![
            final_discover_result(),
            tools_page("a", None, Some(60_000), Some("public")),
        ]);
        let client = final_cache_client(
            transport,
            ClientCacheConfig::default().with_max_ttl(Duration::from_secs(10)),
        )
        .await;

        let listed = client.list_all_tools_with_cache_hints().await.unwrap();

        assert_eq!(listed.ttl_ms, Some(10_000));
    })
    .await;
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test(start_paused = true)]
async fn every_list_kind_has_an_aggregate_helper() {
    bounded(async {
        let transport = MockTransport::with_responses(vec![
            final_discover_result(),
            serde_json::json!({
                "resultType": "complete",
                "resources": [{ "uri": "file://a", "name": "a" }],
                "nextCursor": "1",
                "ttlMs": 40_000,
                "cacheScope": "public"
            }),
            serde_json::json!({
                "resultType": "complete",
                "resources": [{ "uri": "file://b", "name": "b" }],
                "ttlMs": 20_000,
                "cacheScope": "private"
            }),
            serde_json::json!({
                "resultType": "complete",
                "resourceTemplates": [{ "uriTemplate": "file://{id}", "name": "t" }],
                "ttlMs": 15_000,
                "cacheScope": "public"
            }),
            serde_json::json!({
                "resultType": "complete",
                "prompts": [{ "name": "p" }],
                "ttlMs": 25_000
            }),
        ]);
        let client = final_cache_client(transport, ClientCacheConfig::default()).await;

        let resources = client.list_all_resources_with_cache_hints().await.unwrap();
        assert_eq!(resources.items.len(), 2);
        assert_eq!(resources.ttl_ms, Some(20_000));
        assert_eq!(resources.cache_scope, Some(CacheScope::Private));

        let templates = client
            .list_all_resource_templates_with_cache_hints()
            .await
            .unwrap();
        assert_eq!(templates.items[0].name, "t");
        assert_eq!(templates.ttl_ms, Some(15_000));
        assert_eq!(templates.cache_scope, Some(CacheScope::Public));

        let prompts = client.list_all_prompts_with_cache_hints().await.unwrap();
        assert_eq!(prompts.items[0].name, "p");
        assert_eq!(prompts.ttl_ms, Some(25_000));
        assert_eq!(prompts.cache_scope, None);
    })
    .await;
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test]
async fn final_tool_call_refreshes_stale_schema_and_retries_once() {
    let transport = MockTransport::with_replies(vec![
        MockReply::Result(final_discover_result()),
        MockReply::Result(cacheable_tools_result("changing-tool")),
        MockReply::Error(JsonRpcError::header_mismatch("stale x-mcp-header mapping")),
        MockReply::Result(cacheable_tools_result("changing-tool")),
        MockReply::Result(serde_json::json!({
            "resultType": "complete",
            "content": [{"type": "text", "text": "retried"}]
        })),
    ]);
    let outgoing = transport.outgoing.clone();
    let client = McpClient::builder()
        .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
        .request_log_level(LogLevel::Warning)
        .connect_simple(transport)
        .await
        .unwrap();
    client.discover("test-client", "1.0.0").await.unwrap();
    client.list_tools().await.unwrap();

    let result = client
        .call_tool("changing-tool", serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(result.first_text(), Some("retried"));

    let messages: Vec<serde_json::Value> = outgoing
        .lock()
        .unwrap()
        .iter()
        .map(|message| serde_json::from_str(message).unwrap())
        .collect();
    let methods: Vec<&str> = messages
        .iter()
        .map(|message| message["method"].as_str().unwrap())
        .collect();
    assert_eq!(
        methods,
        [
            "server/discover",
            "tools/list",
            "tools/call",
            "tools/list",
            "tools/call"
        ]
    );
    for message in messages {
        assert_eq!(
            message["params"]["_meta"]["io.modelcontextprotocol/logLevel"], "warning",
            "every request in the retry flow must retain the configured threshold"
        );
    }
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test]
async fn final_call_tool_as_task_sends_no_legacy_task_parameter() {
    let transport = MockTransport::with_responses(vec![
        final_discover_result(),
        serde_json::json!({
            "resultType": "task",
            "taskId": "task-final",
            "status": "working",
            "createdAt": "2026-07-31T00:00:00Z",
            "lastUpdatedAt": "2026-07-31T00:00:00Z",
            "ttlMs": null,
            "pollIntervalMs": 50
        }),
    ]);
    let outgoing = transport.outgoing.clone();
    let client = McpClient::builder()
        .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
        .with_tasks()
        .connect_simple(transport)
        .await
        .unwrap();
    client.discover("test-client", "1.0.0").await.unwrap();

    let created = client
        .call_tool_as_task("long-tool", serde_json::json!({}), None)
        .await
        .unwrap();
    assert_eq!(created.task.task_id, "task-final");

    let messages = outgoing.lock().unwrap();
    let call: serde_json::Value = serde_json::from_str(&messages[1]).unwrap();
    assert_eq!(call["method"], "tools/call");
    assert!(
        call["params"].get("task").is_none(),
        "final tools/call leaked the legacy task parameter: {call}"
    );
    assert!(
        call["params"]["_meta"]["io.modelcontextprotocol/clientCapabilities"]["extensions"]
            .get(crate::protocol::TASKS_EXTENSION_ID)
            .is_some()
    );
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test]
async fn final_stale_schema_retry_is_bounded() {
    let transport = MockTransport::with_replies(vec![
        MockReply::Result(final_discover_result()),
        MockReply::Result(cacheable_tools_result("changing-tool")),
        MockReply::Error(JsonRpcError::header_mismatch("first rejection")),
        MockReply::Result(cacheable_tools_result("changing-tool")),
        MockReply::Error(JsonRpcError::header_mismatch("second rejection")),
    ]);
    let outgoing = transport.outgoing.clone();
    let client = McpClient::builder()
        .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
        .connect_simple(transport)
        .await
        .unwrap();
    client.discover("test-client", "1.0.0").await.unwrap();
    client.list_tools().await.unwrap();

    let error = client
        .call_tool("changing-tool", serde_json::json!({}))
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        Error::JsonRpc(error) if error.code == McpErrorCode::HeaderMismatch.code()
    ));
    assert_eq!(outgoing.lock().unwrap().len(), 5);
}

#[tokio::test]
async fn legacy_tool_call_does_not_retry_a_header_mismatch() {
    let transport = MockTransport::with_replies(vec![
        MockReply::Result(mock_initialize_response()),
        MockReply::Error(JsonRpcError::header_mismatch("legacy rejection")),
    ]);
    let outgoing = transport.outgoing.clone();
    let client = McpClient::connect(transport).await.unwrap();
    client.initialize("test-client", "1.0.0").await.unwrap();

    let error = client
        .call_tool("changing-tool", serde_json::json!({}))
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        Error::JsonRpc(error) if error.code == McpErrorCode::HeaderMismatch.code()
    ));
    let messages = outgoing.lock().unwrap();
    assert_eq!(messages.len(), 3);
    assert!(
        !messages
            .iter()
            .any(|message| message.contains("tools/list"))
    );
}

#[test]
fn stale_tool_schema_errors_are_pre_execution_protocol_errors() {
    for error in [
        Error::JsonRpc(JsonRpcError::header_mismatch("mismatch")),
        Error::JsonRpc(JsonRpcError::method_not_found("tool")),
        Error::JsonRpc(JsonRpcError::invalid_params("arguments")),
    ] {
        assert!(is_stale_tool_schema_error(&error));
    }
    assert!(!is_stale_tool_schema_error(&Error::JsonRpc(
        JsonRpcError::internal_error("executed")
    )));
}

#[tokio::test]
async fn test_list_tools() {
    let client = McpClient::connect(MockTransport::with_responses(vec![
        mock_initialize_response(),
        serde_json::json!({
            "tools": [
                {
                    "name": "test_tool",
                    "description": "A test tool",
                    "inputSchema": {
                        "type": "object",
                        "properties": {}
                    }
                }
            ]
        }),
    ]))
    .await
    .unwrap();

    client.initialize("test-client", "1.0.0").await.unwrap();
    let tools = client.list_tools().await.unwrap();

    assert_eq!(tools.tools.len(), 1);
    assert_eq!(tools.tools[0].name, "test_tool");
}

#[tokio::test]
async fn test_call_tool() {
    let client = McpClient::connect(MockTransport::with_responses(vec![
        mock_initialize_response(),
        serde_json::json!({
            "content": [
                {
                    "type": "text",
                    "text": "Tool result"
                }
            ]
        }),
    ]))
    .await
    .unwrap();

    client.initialize("test-client", "1.0.0").await.unwrap();
    let result = client
        .call_tool("test_tool", serde_json::json!({"arg": "value"}))
        .await
        .unwrap();

    assert!(!result.content.is_empty());
}

#[tokio::test]
async fn test_list_resources() {
    let client = McpClient::connect(MockTransport::with_responses(vec![
        mock_initialize_response(),
        serde_json::json!({
            "resources": [
                {
                    "uri": "file://test.txt",
                    "name": "Test File"
                }
            ]
        }),
    ]))
    .await
    .unwrap();

    client.initialize("test-client", "1.0.0").await.unwrap();
    let resources = client.list_resources().await.unwrap();

    assert_eq!(resources.resources.len(), 1);
    assert_eq!(resources.resources[0].uri, "file://test.txt");
}

#[tokio::test]
async fn test_read_resource() {
    let client = McpClient::connect(MockTransport::with_responses(vec![
        mock_initialize_response(),
        serde_json::json!({
            "contents": [
                {
                    "uri": "file://test.txt",
                    "text": "File contents"
                }
            ]
        }),
    ]))
    .await
    .unwrap();

    client.initialize("test-client", "1.0.0").await.unwrap();
    let result = client.read_resource("file://test.txt").await.unwrap();

    assert_eq!(result.contents.len(), 1);
    assert_eq!(result.contents[0].text.as_deref(), Some("File contents"));
}

#[tokio::test]
async fn test_list_prompts() {
    let client = McpClient::connect(MockTransport::with_responses(vec![
        mock_initialize_response(),
        serde_json::json!({
            "prompts": [
                {
                    "name": "test_prompt",
                    "description": "A test prompt"
                }
            ]
        }),
    ]))
    .await
    .unwrap();

    client.initialize("test-client", "1.0.0").await.unwrap();
    let prompts = client.list_prompts().await.unwrap();

    assert_eq!(prompts.prompts.len(), 1);
    assert_eq!(prompts.prompts[0].name, "test_prompt");
}

#[tokio::test]
async fn test_get_prompt() {
    let client = McpClient::connect(MockTransport::with_responses(vec![
        mock_initialize_response(),
        serde_json::json!({
            "messages": [
                {
                    "role": "user",
                    "content": {
                        "type": "text",
                        "text": "Prompt message"
                    }
                }
            ]
        }),
    ]))
    .await
    .unwrap();

    client.initialize("test-client", "1.0.0").await.unwrap();
    let result = client.get_prompt("test_prompt", None).await.unwrap();

    assert_eq!(result.messages.len(), 1);
}

#[tokio::test]
async fn test_ping() {
    let client = McpClient::connect(MockTransport::with_responses(vec![
        mock_initialize_response(),
        serde_json::json!({}),
    ]))
    .await
    .unwrap();

    client.initialize("test-client", "1.0.0").await.unwrap();
    let result = client.ping().await;
    assert!(result.is_ok());
}

#[tokio::test]
async fn test_with_roots() {
    let roots = vec![Root::new("file:///test")];
    let client = McpClient::builder()
        .with_roots(roots)
        .connect_simple(MockTransport::with_responses(vec![]))
        .await
        .unwrap();

    let current_roots = client.roots().await;
    assert_eq!(current_roots.len(), 1);
}

#[tokio::test]
async fn test_roots_management() {
    let client = McpClient::connect(MockTransport::with_responses(vec![
        mock_initialize_response(),
    ]))
    .await
    .unwrap();

    // Initially no roots
    assert!(client.roots().await.is_empty());

    // Add a root before initialization (no notification sent)
    client.add_root(Root::new("file:///project")).await.unwrap();
    assert_eq!(client.roots().await.len(), 1);

    // Initialize
    client.initialize("test-client", "1.0.0").await.unwrap();

    // Remove a root
    let removed = client.remove_root("file:///project").await.unwrap();
    assert!(removed);
    assert!(client.roots().await.is_empty());

    // Try to remove non-existent root
    let not_removed = client.remove_root("file:///nonexistent").await.unwrap();
    assert!(!not_removed);
}

#[tokio::test]
async fn test_list_roots() {
    let roots = vec![
        Root::new("file:///project1"),
        Root::with_name("file:///project2", "Project 2"),
    ];
    let client = McpClient::builder()
        .with_roots(roots)
        .connect_simple(MockTransport::with_responses(vec![]))
        .await
        .unwrap();

    let result = client.list_roots().await;
    assert_eq!(result.roots.len(), 2);
    assert_eq!(result.roots[1].name, Some("Project 2".to_string()));
}

#[test]
fn test_builder_with_sampling() {
    let builder = McpClientBuilder::new().with_sampling();
    assert!(builder.capabilities.sampling.is_some());
}

#[test]
fn test_builder_with_elicitation() {
    let builder = McpClientBuilder::new().with_elicitation();
    assert!(builder.capabilities.elicitation.is_some());
}

#[test]
fn with_elicitation_keeps_declared_modes_and_accepts_forms() {
    use serde_json::json;

    for (declared, expected) in [
        (ClientCapabilities::default(), json!({})),
        (elicitation_capabilities(false, false), json!({})),
        (elicitation_capabilities(true, false), json!({"form": {}})),
        (
            elicitation_capabilities(false, true),
            json!({"form": {}, "url": {}}),
        ),
        (
            elicitation_capabilities(true, true),
            json!({"form": {}, "url": {}}),
        ),
    ] {
        let context = format!("{declared:?}");
        let builder = McpClientBuilder::new()
            .with_capabilities(declared)
            .with_elicitation();
        let sent = serde_json::to_value(&builder.capabilities).unwrap();
        assert_eq!(sent, json!({"elicitation": expected}), "{context}");
    }
}

#[test]
fn builder_adds_protocol_extension_without_replacing_other_capabilities() {
    let extension = crate::ExtensionDeclaration::new(
        "com.example/rendering",
        serde_json::json!({"formats": ["html"]}),
    )
    .unwrap();
    let builder = McpClientBuilder::new()
        .with_sampling()
        .with_protocol_extension(extension);

    assert!(builder.capabilities.sampling.is_some());
    assert_eq!(
        builder.capabilities.extensions.as_ref().unwrap()["com.example/rendering"]["formats"][0],
        "html"
    );
}

#[test]
fn test_builder_chaining() {
    let builder = McpClientBuilder::new()
        .with_sampling()
        .with_elicitation()
        .with_roots(vec![Root::new("file:///project")]);
    assert!(builder.capabilities.sampling.is_some());
    assert!(builder.capabilities.elicitation.is_some());
    assert!(builder.capabilities.roots.is_some());
}

#[tokio::test]
async fn test_bidirectional_sampling_round_trip() {
    use crate::protocol::{
        ContentRole, CreateMessageParams, CreateMessageResult, SamplingContent,
        SamplingContentOrArray,
    };

    // A handler that records whether handle_create_message was called
    struct RecordingHandler {
        called: Arc<AtomicBool>,
    }

    #[async_trait]
    impl ClientHandler for RecordingHandler {
        async fn handle_create_message(
            &self,
            _params: CreateMessageParams,
        ) -> std::result::Result<CreateMessageResult, tower_mcp_types::JsonRpcError> {
            self.called.store(true, Ordering::SeqCst);
            Ok(CreateMessageResult {
                content: SamplingContentOrArray::Single(SamplingContent::Text {
                    text: "test response".to_string(),
                    annotations: None,
                    meta: None,
                }),
                model: "test-model".to_string(),
                role: ContentRole::Assistant,
                stop_reason: Some("end_turn".to_string()),
                meta: None,
            })
        }
    }

    let called = Arc::new(AtomicBool::new(false));
    let handler = RecordingHandler {
        called: called.clone(),
    };

    // Build a mock transport, keeping a clone of incoming_tx so we can
    // inject a server-initiated request after the transport is consumed.
    let (inject_tx, rx) = mpsc::channel::<String>(32);
    let responses = vec![mock_initialize_response()];
    let inject_tx_clone = inject_tx.clone();

    let transport = MockTransport {
        responses: Arc::new(Mutex::new(
            responses.into_iter().map(MockReply::Result).collect(),
        )),
        response_idx: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        incoming_tx: inject_tx,
        incoming_rx: rx,
        outgoing: Arc::new(Mutex::new(Vec::new())),
        connected: Arc::new(AtomicBool::new(true)),
        notification_error: Arc::new(Mutex::new(None)),
    };

    let client = McpClient::builder()
        .with_sampling()
        .connect(transport, handler)
        .await
        .unwrap();

    // Initialize the client (this sends initialize request + notification)
    client.initialize("test-client", "1.0.0").await.unwrap();

    // Inject a server-initiated sampling/createMessage request
    let sampling_request = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 100,
        "method": "sampling/createMessage",
        "params": {
            "messages": [
                {
                    "role": "user",
                    "content": {
                        "type": "text",
                        "text": "Hello"
                    }
                }
            ],
            "maxTokens": 100
        }
    });
    inject_tx_clone
        .send(sampling_request.to_string())
        .await
        .unwrap();

    // Give the background loop time to process
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    // Verify the handler was called
    assert!(
        called.load(Ordering::SeqCst),
        "handle_create_message should have been called"
    );
}

#[tokio::test]
async fn handler_observes_wire_ids_for_concurrent_server_requests() {
    use crate::protocol::{ElicitRequestParams, ElicitResult};

    #[derive(Clone)]
    struct RecordingHandler {
        both_started: Arc<tokio::sync::Barrier>,
        seen: mpsc::Sender<(String, Option<RequestId>, Option<RequestId>)>,
    }

    #[async_trait]
    impl ClientHandler for RecordingHandler {
        async fn handle_elicit(
            &self,
            params: ElicitRequestParams,
        ) -> std::result::Result<ElicitResult, JsonRpcError> {
            let ElicitRequestParams::Form(params) = params else {
                panic!("expected form elicitation");
            };
            self.both_started.wait().await;
            let id = self.current_request_id();
            let handler = self.clone();
            let spawned_id = tokio::spawn(async move { handler.current_request_id() })
                .await
                .unwrap();
            self.seen
                .send((params.message, id, spawned_id))
                .await
                .unwrap();
            Ok(ElicitResult::decline())
        }
    }

    let transport = MockTransport::with_responses(vec![mock_initialize_response()]);
    let inject = transport.incoming_tx.clone();
    let (seen, mut observed) = mpsc::channel(2);
    let handler = RecordingHandler {
        both_started: Arc::new(tokio::sync::Barrier::new(2)),
        seen,
    };

    let client = McpClient::builder()
        .with_elicitation()
        .connect(transport, handler)
        .await
        .unwrap();
    client.initialize("test-client", "1.0.0").await.unwrap();

    let mut sent_ids = HashMap::new();
    for (message, id) in [
        ("first", serde_json::json!(100)),
        ("second", serde_json::json!("100")),
    ] {
        let request = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "elicitation/create",
            "params": {
                "message": message,
                "requestedSchema": {"type": "object", "properties": {}, "required": []}
            }
        });
        sent_ids.insert(message, request["id"].clone());
        inject.send(request.to_string()).await.unwrap();
    }

    for _ in 0..sent_ids.len() {
        let (message, id, spawned_id) =
            tokio::time::timeout(Duration::from_secs(5), observed.recv())
                .await
                .expect("both handlers should run concurrently")
                .unwrap();
        assert_eq!(
            serde_json::to_value(id).unwrap(),
            sent_ids.remove(message.as_str()).unwrap()
        );
        assert_eq!(spawned_id, None, "a spawned task should have no request ID");
    }
}

// =========================================================================
// Server-initiated request cancellation (#1483)
// =========================================================================

#[tokio::test]
async fn cancelled_server_request_gets_no_reply_and_the_handler_observes_it() {
    use crate::protocol::{ElicitRequestParams, ElicitResult};

    // Waits on its own CancellationToken instead of completing on its
    // own, so the test proves the reply is suppressed rather than merely
    // winning a race against a fast handler.
    struct WaitingHandler {
        started: Arc<tokio::sync::Notify>,
        saw_cancel: Arc<AtomicBool>,
    }

    #[async_trait]
    impl ClientHandler for WaitingHandler {
        async fn handle_elicit(
            &self,
            _params: ElicitRequestParams,
        ) -> std::result::Result<ElicitResult, JsonRpcError> {
            self.started.notify_one();
            let token = self
                .current_cancellation_token()
                .expect("token available while handling elicitation/create");
            token.cancelled().await;
            self.saw_cancel.store(true, Ordering::SeqCst);
            Err(JsonRpcError::internal_error("cancelled"))
        }
    }

    let started = Arc::new(tokio::sync::Notify::new());
    let saw_cancel = Arc::new(AtomicBool::new(false));
    let handler = WaitingHandler {
        started: started.clone(),
        saw_cancel: saw_cancel.clone(),
    };

    let (inject_tx, rx) = mpsc::channel::<String>(32);
    let outgoing = Arc::new(Mutex::new(Vec::new()));
    let transport = MockTransport {
        responses: Arc::new(Mutex::new(vec![MockReply::Result(
            mock_initialize_response(),
        )])),
        response_idx: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        incoming_tx: inject_tx.clone(),
        incoming_rx: rx,
        outgoing: outgoing.clone(),
        connected: Arc::new(AtomicBool::new(true)),
        notification_error: Arc::new(Mutex::new(None)),
    };

    let client = McpClient::builder()
        .with_elicitation()
        .connect(transport, handler)
        .await
        .unwrap();
    client.initialize("test-client", "1.0.0").await.unwrap();

    inject_tx
        .send(
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 100,
                "method": "elicitation/create",
                "params": {
                    "message": "need input",
                    "requestedSchema": {"type": "object", "properties": {}, "required": []}
                }
            })
            .to_string(),
        )
        .await
        .unwrap();

    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .expect("handler should have started");

    inject_tx
        .send(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "notifications/cancelled",
                "params": {"requestId": 100}
            })
            .to_string(),
        )
        .await
        .unwrap();

    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !saw_cancel.load(Ordering::SeqCst) {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("handler should have observed cancellation via current_cancellation_token()");

    // Give the outcome time to reach the loop and (if it were going to)
    // get written to the transport.
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    let sent = outgoing.lock().unwrap().clone();
    assert!(
        !sent.iter().any(|msg| {
            serde_json::from_str::<serde_json::Value>(msg)
                .ok()
                .and_then(|value| value.get("id").cloned())
                == Some(serde_json::json!(100))
        }),
        "a reply for the cancelled request must not be sent: {sent:?}"
    );
}

#[tokio::test]
async fn client_handler_can_call_back_into_the_client_without_deadlocking() {
    // Before #1483, the message loop awaited a server-initiated request's
    // handler inline, so a handler that called back into the same client
    // (e.g. `ping()`) would deadlock: the reentrant call's own response
    // could never reach the loop that was blocked waiting on the handler.
    struct ReentrantHandler {
        client: Arc<tokio::sync::OnceCell<McpClient>>,
        completed: Arc<AtomicBool>,
    }

    #[async_trait]
    impl ClientHandler for ReentrantHandler {
        async fn handle_list_roots(&self) -> std::result::Result<ListRootsResult, JsonRpcError> {
            let client = self
                .client
                .get()
                .expect("client set before the server request arrives");
            client
                .ping()
                .await
                .map_err(|error| JsonRpcError::internal_error(error.to_string()))?;
            self.completed.store(true, Ordering::SeqCst);
            Ok(ListRootsResult {
                roots: vec![],
                meta: None,
            })
        }
    }

    let client_cell = Arc::new(tokio::sync::OnceCell::new());
    let completed = Arc::new(AtomicBool::new(false));
    let handler = ReentrantHandler {
        client: client_cell.clone(),
        completed: completed.clone(),
    };

    let (inject_tx, rx) = mpsc::channel::<String>(32);
    let transport = MockTransport {
        responses: Arc::new(Mutex::new(vec![
            MockReply::Result(mock_initialize_response()),
            MockReply::Result(serde_json::json!({})),
        ])),
        response_idx: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        incoming_tx: inject_tx.clone(),
        incoming_rx: rx,
        outgoing: Arc::new(Mutex::new(Vec::new())),
        connected: Arc::new(AtomicBool::new(true)),
        notification_error: Arc::new(Mutex::new(None)),
    };

    let client = McpClient::builder()
        .connect(transport, handler)
        .await
        .unwrap();
    client.initialize("test-client", "1.0.0").await.unwrap();
    client_cell
        .set(client)
        .unwrap_or_else(|_| panic!("client cell is set exactly once"));

    inject_tx
        .send(
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 200,
                "method": "roots/list"
            })
            .to_string(),
        )
        .await
        .unwrap();

    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !completed.load(Ordering::SeqCst) {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("reentrant call should complete without deadlocking the message loop");
}

#[tokio::test]
async fn cancellation_id_matching_is_exact_not_stringified() {
    // A cancellation whose requestId is the string "1" must not cancel a
    // server request with numeric id 1: JSON-RPC treats them as distinct
    // ids, unlike the deliberately lenient fallback response correlation
    // uses (rmcp-compat note in handle_response).
    struct WaitingHandler {
        started: Arc<tokio::sync::Notify>,
        finished: Arc<AtomicBool>,
    }

    #[async_trait]
    impl ClientHandler for WaitingHandler {
        async fn handle_list_roots(&self) -> std::result::Result<ListRootsResult, JsonRpcError> {
            self.started.notify_one();
            // Give a wrongly-matched cancellation a chance to land before
            // this returns.
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            let cancelled = self
                .current_cancellation_token()
                .map(|token| token.is_cancelled())
                .unwrap_or(false);
            self.finished.store(true, Ordering::SeqCst);
            if cancelled {
                Err(JsonRpcError::internal_error(
                    "wrongly cancelled by a stringified id",
                ))
            } else {
                Ok(ListRootsResult {
                    roots: vec![],
                    meta: None,
                })
            }
        }
    }

    let started = Arc::new(tokio::sync::Notify::new());
    let finished = Arc::new(AtomicBool::new(false));
    let handler = WaitingHandler {
        started: started.clone(),
        finished: finished.clone(),
    };

    let (inject_tx, rx) = mpsc::channel::<String>(32);
    let outgoing = Arc::new(Mutex::new(Vec::new()));
    let transport = MockTransport {
        responses: Arc::new(Mutex::new(vec![MockReply::Result(
            mock_initialize_response(),
        )])),
        response_idx: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        incoming_tx: inject_tx.clone(),
        incoming_rx: rx,
        outgoing: outgoing.clone(),
        connected: Arc::new(AtomicBool::new(true)),
        notification_error: Arc::new(Mutex::new(None)),
    };

    let client = McpClient::builder()
        .connect(transport, handler)
        .await
        .unwrap();
    client.initialize("test-client", "1.0.0").await.unwrap();

    // Server request with numeric id 1.
    inject_tx
        .send(
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "roots/list"
            })
            .to_string(),
        )
        .await
        .unwrap();

    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .expect("handler should have started");

    // A cancellation for the *string* id "1" must not match it.
    inject_tx
        .send(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "notifications/cancelled",
                "params": {"requestId": "1"}
            })
            .to_string(),
        )
        .await
        .unwrap();

    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !finished.load(Ordering::SeqCst) {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("handler should finish on its own");

    // Give the reply time to reach the transport.
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    let sent = outgoing.lock().unwrap().clone();
    assert!(
        sent.iter().any(|msg| {
            let value: serde_json::Value = serde_json::from_str(msg).unwrap();
            value.get("id") == Some(&serde_json::json!(1)) && value.get("result").is_some()
        }),
        "the reply for numeric id 1 should still be sent: {sent:?}"
    );
}

// =========================================================================
// Server request with an invalid id (#1558)
// =========================================================================

#[tokio::test]
async fn server_request_with_a_non_integer_non_string_id_gets_an_invalid_request_error() {
    struct CountingHandler {
        roots_calls: Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait]
    impl ClientHandler for CountingHandler {
        async fn handle_list_roots(&self) -> std::result::Result<ListRootsResult, JsonRpcError> {
            self.roots_calls.fetch_add(1, Ordering::SeqCst);
            Ok(ListRootsResult {
                roots: vec![],
                meta: None,
            })
        }
    }

    let roots_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (inject_tx, rx) = mpsc::channel::<String>(32);
    let outgoing = Arc::new(Mutex::new(Vec::new()));
    let transport = MockTransport {
        responses: Arc::new(Mutex::new(vec![MockReply::Result(
            mock_initialize_response(),
        )])),
        response_idx: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        incoming_tx: inject_tx.clone(),
        incoming_rx: rx,
        outgoing: outgoing.clone(),
        connected: Arc::new(AtomicBool::new(true)),
        notification_error: Arc::new(Mutex::new(None)),
    };
    let client = McpClient::builder()
        .connect(
            transport,
            CountingHandler {
                roots_calls: roots_calls.clone(),
            },
        )
        .await
        .unwrap();
    client.initialize("test-client", "1.0.0").await.unwrap();
    let before = outgoing.lock().unwrap().len();

    // A float, a boolean, an object, an array, null, and an integer too
    // large for i64: none is a string or a signed integer.
    let bad_ids = [
        "1.5",
        "true",
        "{\"a\":1}",
        "[1]",
        "null",
        "18446744073709551615",
    ];
    for id in bad_ids {
        for method in ["ping", "roots/list"] {
            inject_tx
                .send(format!(
                    r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}"}}"#
                ))
                .await
                .unwrap();
        }
    }
    // A well-formed integer id still gets its normal reply.
    inject_tx
        .send(r#"{"jsonrpc":"2.0","id":7,"method":"ping"}"#.to_string())
        .await
        .unwrap();

    let expected = bad_ids.len() * 2 + 1;
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while outgoing.lock().unwrap().len() - before < expected {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("every request should be answered");

    let sent: Vec<serde_json::Value> = outgoing.lock().unwrap()[before..]
        .iter()
        .map(|msg| serde_json::from_str(msg).unwrap())
        .collect();
    let (pongs, errors): (Vec<_>, Vec<_>) =
        sent.iter().partition(|msg| msg.get("result").is_some());
    assert_eq!(errors.len(), bad_ids.len() * 2, "sent: {sent:?}");
    for error in errors {
        assert_eq!(error["id"], serde_json::Value::Null, "{error}");
        assert_eq!(error["error"]["code"], -32600, "{error}");
    }
    assert_eq!(pongs.len(), 1, "sent: {sent:?}");
    assert_eq!(pongs[0]["id"], 7);
    assert_eq!(pongs[0]["result"], serde_json::json!({}));
    assert_eq!(
        roots_calls.load(Ordering::SeqCst),
        0,
        "the handler must not run for an invalid request"
    );
}

#[tokio::test]
async fn test_list_resource_templates() {
    let client = McpClient::connect(MockTransport::with_responses(vec![
        mock_initialize_response(),
        serde_json::json!({
            "resourceTemplates": [
                {
                    "uriTemplate": "file:///{path}",
                    "name": "File Template",
                    "description": "A file template"
                }
            ]
        }),
    ]))
    .await
    .unwrap();

    client.initialize("test-client", "1.0.0").await.unwrap();
    let result = client.list_resource_templates().await.unwrap();

    assert_eq!(result.resource_templates.len(), 1);
    assert_eq!(result.resource_templates[0].name, "File Template");
}

#[tokio::test]
async fn test_list_all_tools_single_page() {
    let client = McpClient::connect(MockTransport::with_responses(vec![
        mock_initialize_response(),
        serde_json::json!({
            "tools": [
                {
                    "name": "tool_a",
                    "description": "Tool A",
                    "inputSchema": { "type": "object", "properties": {} }
                },
                {
                    "name": "tool_b",
                    "description": "Tool B",
                    "inputSchema": { "type": "object", "properties": {} }
                }
            ]
        }),
    ]))
    .await
    .unwrap();

    client.initialize("test-client", "1.0.0").await.unwrap();
    let tools = client.list_all_tools().await.unwrap();

    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0].name, "tool_a");
    assert_eq!(tools[1].name, "tool_b");
}

#[tokio::test]
async fn test_list_all_tools_paginated() {
    let client = McpClient::connect(MockTransport::with_responses(vec![
        mock_initialize_response(),
        // First page with a next_cursor
        serde_json::json!({
            "tools": [
                {
                    "name": "tool_a",
                    "description": "Tool A",
                    "inputSchema": { "type": "object", "properties": {} }
                }
            ],
            "nextCursor": "page2"
        }),
        // Second page with no next_cursor
        serde_json::json!({
            "tools": [
                {
                    "name": "tool_b",
                    "description": "Tool B",
                    "inputSchema": { "type": "object", "properties": {} }
                }
            ]
        }),
    ]))
    .await
    .unwrap();

    client.initialize("test-client", "1.0.0").await.unwrap();
    let tools = client.list_all_tools().await.unwrap();

    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0].name, "tool_a");
    assert_eq!(tools[1].name, "tool_b");
}

#[tokio::test]
async fn test_call_tool_text_success() {
    let client = McpClient::connect(MockTransport::with_responses(vec![
        mock_initialize_response(),
        serde_json::json!({
            "content": [
                { "type": "text", "text": "Hello " },
                { "type": "text", "text": "World" }
            ]
        }),
    ]))
    .await
    .unwrap();

    client.initialize("test-client", "1.0.0").await.unwrap();
    let text = client
        .call_tool_text("test_tool", serde_json::json!({}))
        .await
        .unwrap();

    assert_eq!(text, "Hello World");
}

#[tokio::test]
async fn test_call_tool_text_error() {
    let client = McpClient::connect(MockTransport::with_responses(vec![
        mock_initialize_response(),
        serde_json::json!({
            "content": [
                { "type": "text", "text": "something went wrong" }
            ],
            "isError": true
        }),
    ]))
    .await
    .unwrap();

    client.initialize("test-client", "1.0.0").await.unwrap();
    let result = client
        .call_tool_text("test_tool", serde_json::json!({}))
        .await;

    assert!(result.is_err());
    let err = result.unwrap_err();
    assert!(
        err.to_string().contains("something went wrong"),
        "Error message should contain tool error text, got: {}",
        err
    );
}

#[tokio::test]
async fn test_server_notification_parsing() {
    let notification = parse_server_notification("notifications/tools/list_changed", None);
    assert!(matches!(notification, ServerNotification::ToolsListChanged));

    let notification = parse_server_notification("notifications/resources/list_changed", None);
    assert!(matches!(
        notification,
        ServerNotification::ResourcesListChanged
    ));

    let notification = parse_server_notification(
        "notifications/resources/updated",
        Some(serde_json::json!({"uri": "file:///test"})),
    );
    match notification {
        ServerNotification::ResourceUpdated { uri } => {
            assert_eq!(uri, "file:///test");
        }
        _ => panic!("Expected ResourceUpdated"),
    }

    let notification =
        parse_server_notification("custom/notification", Some(serde_json::json!({"data": 42})));
    match notification {
        ServerNotification::Unknown { method, params } => {
            assert_eq!(method, "custom/notification");
            assert!(params.is_some());
        }
        _ => panic!("Expected Unknown"),
    }

    let notification = parse_server_notification(
        notifications::SUBSCRIPTIONS_ACKNOWLEDGED,
        Some(serde_json::json!({
            "_meta": {
                "io.modelcontextprotocol/subscriptionId": 7
            },
            "notifications": {
                "toolsListChanged": true
            }
        })),
    );
    assert!(matches!(
        notification,
        ServerNotification::SubscriptionAcknowledged {
            subscription_id: RequestId::Number(7),
            ..
        }
    ));

    let notification = parse_server_notification(
        notifications::TOOLS_LIST_CHANGED,
        Some(serde_json::json!({
            "_meta": {
                "io.modelcontextprotocol/subscriptionId": "stream-a"
            }
        })),
    );
    assert!(matches!(
        notification,
        ServerNotification::Subscription {
            subscription_id: RequestId::String(id),
            notification,
        } if id == "stream-a"
            && matches!(notification.as_ref(), ServerNotification::ToolsListChanged)
    ));

    let notification = parse_server_notification(
        notifications::CANCELLED,
        Some(serde_json::json!({
            "requestId": 7,
            "reason": "done"
        })),
    );
    assert!(matches!(
        notification,
        ServerNotification::SubscriptionCancelled {
            subscription_id: RequestId::Number(7),
            reason: Some(reason),
        } if reason == "done"
    ));

    let notification = parse_server_notification(
        notifications::TASK_STATUS_CHANGED,
        Some(serde_json::json!({
            "taskId": "legacy-task",
            "status": "completed",
            "createdAt": "2026-08-02T00:00:00Z",
            "lastUpdatedAt": "2026-08-02T00:00:01Z",
            "ttl": null
        })),
    );
    assert!(matches!(
        notification,
        ServerNotification::TaskStatusChanged(TaskStatusParams {
            task_id,
            status: crate::protocol::TaskStatus::Completed,
            ..
        }) if task_id == "legacy-task"
    ));

    let notification = parse_server_notification(
        notifications::TASK_STATUS_CHANGED,
        Some(serde_json::json!({
            "taskId": "final-task",
            "status": "cancelled",
            "createdAt": "2026-08-02T00:00:00Z",
            "lastUpdatedAt": "2026-08-02T00:00:01Z",
            "ttlMs": null,
            "_meta": {
                "io.modelcontextprotocol/subscriptionId": "task-stream"
            }
        })),
    );
    assert!(matches!(
        notification,
        ServerNotification::Subscription {
            subscription_id: RequestId::String(id),
            notification,
        } if id == "task-stream"
            && matches!(
                notification.as_ref(),
                ServerNotification::FinalTaskStatusChanged(params)
                    if params.task.task_id() == "final-task"
                        && params.task.status() == crate::protocol::TaskStatus::Cancelled
            )
    ));
}

// =========================================================================
// handle_response ID correlation
// =========================================================================

fn pending_with(
    ids: &[RequestId],
) -> (
    HashMap<RequestId, PendingRequest>,
    Vec<oneshot::Receiver<Result<serde_json::Value>>>,
) {
    let mut map = HashMap::new();
    let mut rxs = Vec::new();
    for id in ids {
        let (tx, rx) = oneshot::channel();
        map.insert(
            id.clone(),
            PendingRequest {
                method: "test".to_string(),
                response_tx: tx,
                acknowledgment_tx: None,
            },
        );
        rxs.push(rx);
    }
    (map, rxs)
}

#[tokio::test]
async fn test_stringified_numeric_response_id_correlates() {
    // rmcp #1021 analog: a numeric request id 42 answered with a
    // stringified id "42" still correlates.
    let (mut pending, mut rxs) = pending_with(&[RequestId::Number(42)]);

    let response = serde_json::json!({
        "jsonrpc": "2.0",
        "id": "42",
        "result": {"ok": true}
    });
    handle_response(
        &response,
        &mut pending,
        &mut LegacyElicitation::default(),
        None,
    );

    assert!(pending.is_empty(), "pending request should be resolved");
    let result = rxs.remove(0).await.unwrap().unwrap();
    assert_eq!(result, serde_json::json!({"ok": true}));
}

#[tokio::test]
async fn test_integral_float_response_id_correlates() {
    // rmcp #1345 analog: a server that writes every number in float form
    // answers request 42 with 42.0.
    let (mut pending, mut rxs) = pending_with(&[RequestId::Number(42)]);

    let response = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 42.0,
        "result": {"ok": true}
    });
    handle_response(
        &response,
        &mut pending,
        &mut LegacyElicitation::default(),
        None,
    );

    assert!(pending.is_empty(), "pending request should be resolved");
    let result = rxs.remove(0).await.unwrap().unwrap();
    assert_eq!(result, serde_json::json!({"ok": true}));
}

#[tokio::test]
async fn test_exact_string_id_takes_precedence() {
    // A genuine string id "42" must match exactly and win over the
    // numeric interpretation when both are pending.
    let (mut pending, mut rxs) =
        pending_with(&[RequestId::String("42".to_string()), RequestId::Number(42)]);

    let response = serde_json::json!({
        "jsonrpc": "2.0",
        "id": "42",
        "result": {"which": "string"}
    });
    handle_response(
        &response,
        &mut pending,
        &mut LegacyElicitation::default(),
        None,
    );

    // The string entry resolved; the numeric entry is still pending.
    assert_eq!(pending.len(), 1);
    assert!(pending.contains_key(&RequestId::Number(42)));
    let result = rxs.remove(0).await.unwrap().unwrap();
    assert_eq!(result, serde_json::json!({"which": "string"}));
}

#[tokio::test]
async fn test_non_numeric_string_id_does_not_correlate() {
    // A string id that is not the string form of the pending numeric
    // id must not resolve it.
    let (mut pending, _rxs) = pending_with(&[RequestId::Number(42)]);

    let response = serde_json::json!({
        "jsonrpc": "2.0",
        "id": "not-a-number",
        "result": {}
    });
    handle_response(
        &response,
        &mut pending,
        &mut LegacyElicitation::default(),
        None,
    );

    assert_eq!(pending.len(), 1, "numeric request should stay pending");
}

#[tokio::test]
async fn test_response_with_both_result_and_error_fails_as_malformed() {
    // JSON-RPC 2.0 requires exactly one of `result`/`error`. `error` is
    // checked first below, so without the #1481 guard this would resolve
    // as the server's error response instead of failing the call outright.
    let (mut pending, mut rxs) = pending_with(&[RequestId::Number(1)]);

    let response = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": {"ok": true},
        "error": {"code": -32603, "message": "x"}
    });
    handle_response(
        &response,
        &mut pending,
        &mut LegacyElicitation::default(),
        None,
    );

    assert!(pending.is_empty(), "pending request should be resolved");
    let result = rxs.remove(0).await.unwrap();
    match result {
        Err(Error::Transport(msg)) => {
            assert!(
                msg.contains("both result and error"),
                "unexpected message: {msg}"
            );
        }
        other => panic!("expected Error::Transport, got: {other:?}"),
    }
}

// =========================================================================
// URL elicitation without elicitationId (#1624)
// =========================================================================

#[derive(Default)]
struct RecordingElicitHandler {
    seen: Arc<Mutex<Vec<RecordedElicitation>>>,
}

#[derive(Debug)]
struct RecordedElicitation {
    params: crate::protocol::ElicitRequestParams,
    request_id: Option<RequestId>,
}

#[async_trait]
impl ClientHandler for RecordingElicitHandler {
    async fn handle_elicit(
        &self,
        params: crate::protocol::ElicitRequestParams,
    ) -> std::result::Result<crate::protocol::ElicitResult, JsonRpcError> {
        self.seen.lock().unwrap().push(RecordedElicitation {
            params,
            request_id: self.current_request_id(),
        });
        Ok(crate::protocol::ElicitResult {
            action: crate::protocol::ElicitAction::Accept,
            content: None,
            meta: None,
        })
    }
}

/// Client capabilities that name exactly the given elicitation modes.
fn elicitation_capabilities(form: bool, url: bool) -> ClientCapabilities {
    ClientCapabilities {
        elicitation: Some(ElicitationCapability {
            form: form.then(Default::default),
            url: url.then(Default::default),
        }),
        ..ClientCapabilities::default()
    }
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test]
async fn final_client_fulfils_an_id_less_url_elicitation_frame() {
    use crate::protocol::ElicitRequestParams;

    let transport = MockTransport::with_responses(vec![
        final_discover_result(),
        serde_json::json!({
            "resultType": "input_required",
            "inputRequests": {"signin": {
                "method": "elicitation/create",
                "params": {
                    "mode": "url",
                    "message": "Sign in",
                    "url": "https://example.com/oauth/start"
                }
            }},
            "requestState": "opaque"
        }),
        serde_json::json!({
            "resultType": "complete",
            "content": [{"type": "text", "text": "signed in"}]
        }),
    ]);
    let outgoing = transport.outgoing.clone();
    let handler = RecordingElicitHandler::default();
    let seen = handler.seen.clone();
    let client = McpClient::builder()
        .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
        .with_capabilities(elicitation_capabilities(false, true))
        .connect(transport, handler)
        .await
        .unwrap();
    client.discover("test-client", "1.0.0").await.unwrap();

    let result = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        client.call_tool("signin", serde_json::json!({})),
    )
    .await
    .expect("call timed out")
    .unwrap();
    assert_eq!(result.all_text(), "signed in");

    {
        let seen = seen.lock().unwrap();
        let [
            RecordedElicitation {
                params: ElicitRequestParams::FinalUrl(params),
                request_id,
            },
        ] = seen.as_slice()
        else {
            panic!("expected one final URL elicitation, got {seen:?}");
        };
        assert_eq!(params.url, "https://example.com/oauth/start");
        assert_eq!(*request_id, None, "automatic input has no wire request ID");
    }

    let retry: serde_json::Value =
        serde_json::from_str(outgoing.lock().unwrap().last().unwrap()).unwrap();
    assert_eq!(retry["method"], "tools/call");
    assert_eq!(retry["params"]["requestState"], "opaque");
    assert_eq!(
        retry["params"]["inputResponses"]["signin"]["action"],
        "accept"
    );
}

/// The 2025-11-25 `elicitation/create` request still requires `elicitationId`,
/// which an ID-less final-shaped request does not satisfy.
#[tokio::test]
async fn legacy_elicitation_request_still_requires_the_id() {
    use crate::protocol::ElicitRequestParams;

    let transport = MockTransport::with_responses(vec![mock_initialize_response()]);
    let inject = transport.incoming_tx.clone();
    let outgoing = transport.outgoing.clone();
    let handler = RecordingElicitHandler::default();
    let seen = handler.seen.clone();
    let client = McpClient::builder()
        .with_capabilities(elicitation_capabilities(false, true))
        .connect(transport, handler)
        .await
        .unwrap();
    client.initialize("test-client", "1.0.0").await.unwrap();

    let reply_to = |id: i64| {
        let outgoing = outgoing.clone();
        async move {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                    let reply = outgoing.lock().unwrap().iter().find_map(|message| {
                        let frame: serde_json::Value = serde_json::from_str(message).unwrap();
                        (frame["id"] == id && frame.get("method").is_none()).then_some(frame)
                    });
                    match reply {
                        Some(frame) => return frame,
                        None => tokio::task::yield_now().await,
                    }
                }
            })
            .await
            .expect("no reply to the injected request")
        }
    };

    let mut params = serde_json::json!({
        "mode": "url",
        "message": "Sign in",
        "url": "https://example.com/oauth/start"
    });
    let request = |id: i64, params: &serde_json::Value| {
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "elicitation/create",
            "params": params
        })
        .to_string()
    };

    inject.send(request(100, &params)).await.unwrap();
    assert_eq!(reply_to(100).await["error"]["code"], -32602);
    assert!(seen.lock().unwrap().is_empty());

    params["elicitationId"] = serde_json::json!("legacy");
    inject.send(request(101, &params)).await.unwrap();
    assert_eq!(reply_to(101).await["result"]["action"], "accept");
    assert!(matches!(
        seen.lock().unwrap().as_slice(),
        [RecordedElicitation {
            params: ElicitRequestParams::Url(_),
            request_id: Some(RequestId::Number(101)),
        }]
    ));
}

// =========================================================================
// Elicitation modes the client did not declare (#1753)
// =========================================================================

/// Every way a client can advertise elicitation, with the modes it accepts as
/// `(form, url)`.
fn elicitation_declarations() -> Vec<(&'static str, McpClientBuilder, (bool, bool))> {
    let with =
        |form, url| McpClient::builder().with_capabilities(elicitation_capabilities(form, url));
    vec![
        ("no capability", McpClient::builder(), (false, false)),
        (
            "with_elicitation()",
            McpClient::builder().with_elicitation(),
            (true, false),
        ),
        ("empty capability", with(false, false), (true, false)),
        ("form", with(true, false), (true, false)),
        ("url", with(false, true), (false, true)),
        ("form and url", with(true, true), (true, true)),
        (
            "url, then with_elicitation()",
            with(false, true).with_elicitation(),
            (true, true),
        ),
    ]
}

/// Wait for the client's reply to the server request `id`.
async fn client_reply(outgoing: &Mutex<Vec<String>>, id: &serde_json::Value) -> serde_json::Value {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let reply = outgoing.lock().unwrap().iter().find_map(|message| {
                let frame: serde_json::Value = serde_json::from_str(message).unwrap();
                (frame["id"] == *id && frame.get("method").is_none()).then_some(frame)
            });
            match reply {
                Some(frame) => return frame,
                None => tokio::task::yield_now().await,
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no reply to {id}"))
}

/// What a client has to declare for a request, as `(form, url)`, and how the
/// handler sees it. `None` if no declaration makes the request acceptable.
type Acceptance = Option<((bool, bool), &'static str)>;

fn elicitation_cases() -> Vec<(serde_json::Value, Acceptance)> {
    let case = |fields: &[(&str, serde_json::Value)], acceptance| {
        let mut params = serde_json::json!({"message": "m"});
        for (name, value) in fields {
            params[*name] = value.clone();
        }
        (params, acceptance)
    };
    let form = ("mode", serde_json::json!("form"));
    let url = ("mode", serde_json::json!("url"));
    let null = ("mode", serde_json::json!(null));
    let schema = (
        "requestedSchema",
        serde_json::json!({"type": "object", "properties": {}}),
    );
    let link = ("url", serde_json::json!("https://example.com/start"));
    let id = ("elicitationId", serde_json::json!("e"));
    let (f, u, n, s, l, i) = (&form, &url, &null, &schema, &link, &id);
    let fields = |fields: &[&(&'static str, serde_json::Value)]| -> Vec<_> {
        fields.iter().map(|field| (*field).clone()).collect()
    };
    vec![
        case(&fields(&[f, s]), Some(((true, false), "form"))),
        case(&fields(&[s]), Some(((true, false), "form"))),
        case(&fields(&[u, l, i]), Some(((false, true), "url"))),
        // `mode` decides when the fields fit both.
        case(&fields(&[f, s, l, i]), Some(((true, false), "form"))),
        case(&fields(&[u, s, l, i]), Some(((false, true), "url"))),
        case(&fields(&[s, l, i]), Some(((true, false), "form"))),
        // An omitted mode requires form fields.
        case(&fields(&[l, i]), None),
        // `mode` contradicts the fields.
        case(&fields(&[f, l, i]), None),
        case(&fields(&[u, s]), None),
        case(
            &[
                ("mode", serde_json::json!("voice")),
                s.clone(),
                l.clone(),
                i.clone(),
            ],
            None,
        ),
        // `mode` is a string when it is present, so null is not an omission.
        case(&fields(&[n, s]), None),
        case(&fields(&[n, l, i]), None),
        case(&fields(&[n, s, l, i]), None),
        (
            serde_json::json!(["form", "m", {"type": "object", "properties": {}}, null]),
            None,
        ),
    ]
}

fn is_accepted(acceptance: Acceptance, (form, url): (bool, bool)) -> bool {
    acceptance
        .is_some_and(|((needs_form, needs_url), _)| (!needs_form || form) && (!needs_url || url))
}

fn shape_of(params: &crate::protocol::ElicitRequestParams) -> &'static str {
    match params {
        crate::protocol::ElicitRequestParams::Form(_) => "form",
        _ => "url",
    }
}

#[tokio::test]
async fn legacy_elicitation_in_an_undeclared_mode_is_refused_before_the_handler() {
    for (declaration, builder, declared) in elicitation_declarations() {
        let transport = MockTransport::with_responses(vec![mock_initialize_response()]);
        let inject = transport.incoming_tx.clone();
        let outgoing = transport.outgoing.clone();
        let handler = RecordingElicitHandler::default();
        let seen = handler.seen.clone();
        let client = builder.connect(transport, handler).await.unwrap();
        client.initialize("test-client", "1.0.0").await.unwrap();

        // All in flight on one connection, so a reply that carried the wrong
        // id would be matched to the wrong expectation. Ids of both types.
        let requests: Vec<_> = elicitation_cases()
            .into_iter()
            .enumerate()
            .map(|(index, (params, acceptance))| {
                let id = if index % 2 == 0 {
                    serde_json::json!(100 + index)
                } else {
                    serde_json::json!(format!("request-{index}"))
                };
                (id, params, acceptance)
            })
            .collect();
        for (id, params, _) in &requests {
            let request = serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "elicitation/create",
                "params": params
            });
            inject.send(request.to_string()).await.unwrap();
        }

        let mut expected_calls = Vec::new();
        for (id, params, acceptance) in &requests {
            let context = format!("{declaration}: {params}");
            let reply = client_reply(&outgoing, id).await;
            if is_accepted(*acceptance, declared) {
                assert_eq!(reply["result"]["action"], "accept", "{context}: {reply}");
                expected_calls.push((id.to_string(), acceptance.unwrap().1));
            } else {
                assert_eq!(reply["error"]["code"], -32602, "{context}: {reply}");
                assert!(reply.get("result").is_none(), "{context}: {reply}");
            }
        }

        let mut calls: Vec<_> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|call| {
                let id = serde_json::to_value(&call.request_id).unwrap();
                (id.to_string(), shape_of(&call.params))
            })
            .collect();
        calls.sort();
        expected_calls.sort();
        assert_eq!(calls, expected_calls, "{declaration}: handler calls");
        assert!(client.is_connected(), "{declaration}");
    }
}

/// Nothing is advertised before the handshake, so nothing is accepted yet.
#[tokio::test]
async fn elicitation_before_initialize_is_refused() {
    // The mock answers every outgoing frame that has an id, including the
    // refusal, so the handshake gets the second response.
    let transport =
        MockTransport::with_responses(vec![mock_initialize_response(), mock_initialize_response()]);
    let inject = transport.incoming_tx.clone();
    let outgoing = transport.outgoing.clone();
    let handler = RecordingElicitHandler::default();
    let seen = handler.seen.clone();
    let client = McpClient::builder()
        .with_elicitation()
        .connect(transport, handler)
        .await
        .unwrap();
    let form = |id: i64| {
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "elicitation/create",
            "params": {"message": "m", "requestedSchema": {"type": "object", "properties": {}}}
        })
        .to_string()
    };

    inject.send(form(100)).await.unwrap();
    let reply = client_reply(&outgoing, &serde_json::json!(100)).await;
    assert_eq!(reply["error"]["code"], -32602, "{reply}");
    assert!(seen.lock().unwrap().is_empty());

    client.initialize("test-client", "1.0.0").await.unwrap();
    inject.send(form(101)).await.unwrap();
    let reply = client_reply(&outgoing, &serde_json::json!(101)).await;
    assert_eq!(reply["result"]["action"], "accept", "{reply}");
}

/// A raw `initialize` advertises its own capabilities, whatever the builder
/// was given.
#[tokio::test]
async fn a_raw_initialize_decides_which_elicitation_modes_are_accepted() {
    use serde_json::json;

    for (capabilities, accepts_form, accepts_url) in [
        (json!({"elicitation": {"url": {}}}), false, true),
        (json!({}), false, false),
        (json!({"elicitation": {}}), true, false),
        // Only an empty object means form mode. A mode this client does not
        // know adds nothing.
        (json!({"elicitation": {"voice": {}}}), false, false),
        (
            json!({"elicitation": {"voice": {}, "form": {}}}),
            true,
            false,
        ),
        (
            json!({"elicitation": {"voice": {}, "url": {}}}),
            false,
            true,
        ),
        (json!({"elicitation": {"form": null}}), false, false),
        (json!({"elicitation": {"form": []}}), false, false),
        (json!({"elicitation": {"url": []}}), false, false),
        (json!({"elicitation": []}), false, false),
    ] {
        let transport = MockTransport::with_responses(vec![mock_initialize_response()]);
        let inject = transport.incoming_tx.clone();
        let outgoing = transport.outgoing.clone();
        let handler = RecordingElicitHandler::default();
        let client = McpClient::builder()
            .with_elicitation()
            .connect(transport, handler)
            .await
            .unwrap();
        let _: serde_json::Value = client
            .request(
                "initialize",
                &serde_json::json!({
                    "protocolVersion": "2025-11-25",
                    "capabilities": capabilities,
                    "clientInfo": {"name": "raw", "version": "1.0.0"}
                }),
            )
            .await
            .unwrap();
        assert_eq!(
            accepted_modes(&inject, &outgoing, 200).await,
            (false, false)
        );
        client
            .notify("notifications/initialized", &serde_json::json!({}))
            .await
            .unwrap();

        for (id, params, accepted) in [
            (
                100,
                serde_json::json!({
                    "message": "m",
                    "requestedSchema": {"type": "object", "properties": {}}
                }),
                accepts_form,
            ),
            (
                101,
                serde_json::json!({
                    "mode": "url",
                    "message": "m",
                    "elicitationId": "e",
                    "url": "https://example.com/start"
                }),
                accepts_url,
            ),
        ] {
            let request = serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "elicitation/create",
                "params": params
            });
            inject.send(request.to_string()).await.unwrap();
            let reply = client_reply(&outgoing, &serde_json::json!(id)).await;
            if accepted {
                assert_eq!(
                    reply["result"]["action"], "accept",
                    "{capabilities}: {reply}"
                );
            } else {
                assert_eq!(reply["error"]["code"], -32602, "{capabilities}: {reply}");
            }
        }
    }
}

/// Ask for a form and then a URL, and return which of them were accepted.
async fn accepted_modes(
    inject: &mpsc::Sender<String>,
    outgoing: &Mutex<Vec<String>>,
    first_id: i64,
) -> (bool, bool) {
    let form = serde_json::json!({
        "mode": "form",
        "message": "m",
        "requestedSchema": {"type": "object", "properties": {}}
    });
    let url = serde_json::json!({
        "mode": "url",
        "message": "m",
        "elicitationId": "e",
        "url": "https://example.com/start"
    });
    let mut accepted = Vec::new();
    for (id, params) in (first_id..).zip([form, url]) {
        let request = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "elicitation/create",
            "params": params
        });
        inject.send(request.to_string()).await.unwrap();
        let reply = client_reply(outgoing, &serde_json::json!(id)).await;
        let accept = reply["result"]["action"] == "accept";
        assert!(accept || reply["error"]["code"] == -32602, "{reply}");
        accepted.push(accept);
    }
    (accepted[0], accepted[1])
}

#[tokio::test]
async fn an_incomplete_raw_initialize_cannot_be_replaced_by_another_handshake() {
    let transport =
        MockTransport::with_responses(vec![mock_initialize_response(), mock_initialize_response()]);
    let inject = transport.incoming_tx.clone();
    let outgoing = transport.outgoing.clone();
    let client = McpClient::builder()
        .with_elicitation()
        .connect(transport, RecordingElicitHandler::default())
        .await
        .unwrap();
    let raw = serde_json::json!({
        "protocolVersion": "2025-11-25",
        "capabilities": {"elicitation": {"url": {}}},
        "clientInfo": {"name": "raw", "version": "1.0.0"}
    });
    let _: serde_json::Value = client.request("initialize", &raw).await.unwrap();
    let error = client
        .request::<_, serde_json::Value>("initialize", &raw)
        .await
        .unwrap_err();
    assert!(matches!(error, Error::JsonRpc(error) if error.code == -32600));

    let error = client.initialize("test-client", "1.0.0").await.unwrap_err();
    assert_eq!(error.delivery(), Some(Delivery::NotSent));
    assert_eq!(
        accepted_modes(&inject, &outgoing, 100).await,
        (false, false)
    );
    client
        .notify("notifications/initialized", &serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(accepted_modes(&inject, &outgoing, 200).await, (false, true));
}

#[tokio::test]
async fn rejected_initialize_keeps_active_elicitation_until_session_reset() {
    let transport = MockTransport::with_replies(vec![
        MockReply::Result(mock_initialize_response()),
        MockReply::Error(JsonRpcError::invalid_request("already initialized")),
    ]);
    let inject = transport.incoming_tx.clone();
    let outgoing = transport.outgoing.clone();
    let client = McpClient::builder()
        .with_elicitation()
        .connect(transport, RecordingElicitHandler::default())
        .await
        .unwrap();
    client.initialize("test-client", "1.0.0").await.unwrap();

    let error = client
        .request::<_, serde_json::Value>(
            "initialize",
            &serde_json::json!({
                "protocolVersion": "2025-11-25",
                "capabilities": {"elicitation": {"url": {}}},
                "clientInfo": {"name": "test-client", "version": "1.0.0"}
            }),
        )
        .await
        .unwrap_err();
    assert!(matches!(error, Error::JsonRpc(error) if error.code == -32600));
    assert_eq!(accepted_modes(&inject, &outgoing, 100).await, (true, false));

    client.session.reset_transport(false).await.unwrap();
    assert_eq!(
        accepted_modes(&inject, &outgoing, 200).await,
        (false, false)
    );
}

/// Request params whose `_meta` declares the given client capabilities.
fn params_declaring(capabilities: serde_json::Value) -> serde_json::Value {
    serde_json::json!({"_meta": {
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": capabilities
    }})
}

/// On 2025-11-25 only `initialize` declares capabilities, so `_meta` on
/// another request changes nothing, before the handshake or after it.
#[tokio::test]
async fn request_meta_does_not_change_the_accepted_modes_on_2025_11_25() {
    // The mock answers every outgoing frame that has an id, including the
    // replies to the server's requests.
    let transport = MockTransport::with_responses(vec![mock_initialize_response(); 16]);
    let inject = transport.incoming_tx.clone();
    let outgoing = transport.outgoing.clone();
    let client = McpClient::builder()
        .with_elicitation()
        .connect(transport, RecordingElicitHandler::default())
        .await
        .unwrap();

    let url = params_declaring(serde_json::json!({"elicitation": {"url": {}}}));
    let none = params_declaring(serde_json::json!({}));
    let _: serde_json::Value = client.request("server/discover", &url).await.unwrap();
    let modes = accepted_modes(&inject, &outgoing, 100).await;
    assert_eq!(modes, (false, false), "before initialize");

    client.initialize("test-client", "1.0.0").await.unwrap();
    for (first_id, params) in [(200, &url), (300, &none)] {
        let _: serde_json::Value = client.request("ping", params).await.unwrap();
        let modes = accepted_modes(&inject, &outgoing, first_id).await;
        assert_eq!(modes, (true, false), "{params}");
    }
}

/// On 2026-07-28 every request declares the builder's capabilities, whatever
/// `_meta` the caller supplied.
#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test]
async fn the_builder_decides_the_accepted_modes_on_2026_07_28() {
    let transport = MockTransport::with_responses(vec![final_discover_result(); 16]);
    let inject = transport.incoming_tx.clone();
    let outgoing = transport.outgoing.clone();
    let handler = RecordingElicitHandler::default();
    let seen = handler.seen.clone();
    let client = McpClient::builder()
        .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
        .with_capabilities(elicitation_capabilities(false, true))
        .connect(transport, handler)
        .await
        .unwrap();

    client.discover("test-client", "1.0.0").await.unwrap();
    let form = params_declaring(serde_json::json!({"elicitation": {"form": {}}}));
    let _: serde_json::Value = client.request("tools/list", &form).await.unwrap();
    let sent = outgoing
        .lock()
        .unwrap()
        .iter()
        .map(|frame| serde_json::from_str::<serde_json::Value>(frame).unwrap())
        .find(|frame| frame["method"] == "tools/list")
        .unwrap();
    assert_eq!(
        sent["params"]["_meta"]["io.modelcontextprotocol/clientCapabilities"]["elicitation"],
        serde_json::json!({"url": {}})
    );
    let request = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 200,
        "method": "elicitation/create",
        "params": {
            "mode": "url",
            "message": "Sign in",
            "url": "https://example.com/start",
            "elicitationId": "example"
        }
    });
    inject.send(request.to_string()).await.unwrap();
    let reply = client_reply(&outgoing, &serde_json::json!(200)).await;
    assert_eq!(reply["error"]["code"], -32601, "{reply}");
    assert!(seen.lock().unwrap().is_empty());
}

/// The 2026-07-28 revision has no wire error for this: an input request is
/// not a JSON-RPC request. The call fails locally and is not retried.
#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test]
async fn input_required_elicitation_in_an_undeclared_mode_fails_the_call_before_any_handler() {
    let input = |params: &serde_json::Value| serde_json::json!({"method": "elicitation/create", "params": params});
    let cases = elicitation_cases();
    let mut rounds: Vec<_> = cases
        .iter()
        .map(|(params, acceptance)| (serde_json::json!({"only": input(params)}), *acceptance))
        .collect();
    // The final URL shape, which has no `elicitationId`.
    for (params, acceptance) in &cases {
        if params.get("elicitationId").is_some() && params["mode"] == "url" {
            let mut params = params.clone();
            params.as_object_mut().unwrap().remove("elicitationId");
            rounds.push((serde_json::json!({"only": input(&params)}), *acceptance));
        }
    }
    // One undeclared input stops the whole round.
    rounds.push((
        serde_json::json!({"form": input(&cases[0].0), "url": input(&cases[2].0)}),
        Some(((true, true), "mixed")),
    ));

    for (inputs, acceptance) in rounds {
        for (declaration, builder, declared) in elicitation_declarations() {
            let context = format!("{declaration}: {inputs}");
            let transport = MockTransport::with_responses(vec![
                final_discover_result(),
                serde_json::json!({
                    "resultType": "input_required",
                    "inputRequests": inputs,
                    "requestState": "opaque"
                }),
                serde_json::json!({
                    "resultType": "complete",
                    "content": [{"type": "text", "text": "done"}]
                }),
            ]);
            let outgoing = transport.outgoing.clone();
            let handler = RecordingElicitHandler::default();
            let seen = handler.seen.clone();
            let client = builder
                .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
                .connect(transport, handler)
                .await
                .unwrap();
            client.discover("test-client", "1.0.0").await.unwrap();

            let result = tokio::time::timeout(
                Duration::from_secs(5),
                client.call_tool("ask", serde_json::json!({})),
            )
            .await
            .unwrap_or_else(|_| panic!("{context}: call timed out"));
            let shapes: Vec<_> = seen
                .lock()
                .unwrap()
                .iter()
                .map(|call| shape_of(&call.params))
                .collect();
            let attempts = outbound_tool_calls(&outgoing).len();
            if is_accepted(acceptance, declared) {
                assert_eq!(result.unwrap().all_text(), "done", "{context}");
                assert_eq!(shapes.len(), inputs.as_object().unwrap().len(), "{context}");
                if let Some((_, shape @ ("form" | "url"))) = acceptance {
                    assert_eq!(shapes, [shape], "{context}");
                }
                assert_eq!(attempts, 2, "{context}");
            } else {
                let error = result.expect_err(&context);
                assert!(matches!(error, Error::Transport(_)), "{context}: {error:?}");
                assert!(shapes.is_empty(), "{context}: handler must not run");
                assert_eq!(attempts, 1, "{context}: the call must not be retried");
            }
        }
    }
}

// =========================================================================
// SEP-1330 enum shapes reach the handler intact (#1652)
// =========================================================================

/// One form elicitation carrying every SEP-1330 enum shape from the
/// 2026-07-28 schema, with every optional keyword set.
fn sep1330_form_params() -> serde_json::Value {
    serde_json::json!({
        "mode": "form",
        "message": "Choose",
        "requestedSchema": {
            "type": "object",
            "properties": {
                "untitledSingle": {
                    "type": "string",
                    "title": "Color",
                    "description": "Pick one",
                    "enum": ["red", "green"],
                    "default": "red"
                },
                "titledSingle": {
                    "type": "string",
                    "title": "Color",
                    "description": "Pick one",
                    "oneOf": [
                        {"const": "#FF0000", "title": "Red"},
                        {"const": "#00FF00", "title": "Green"}
                    ],
                    "default": "#00FF00"
                },
                "legacyEnum": {
                    "type": "string",
                    "enum": ["red", "green"],
                    "enumNames": ["Red", "Green"],
                    "default": "green"
                },
                "untitledMulti": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 2,
                    "items": {"type": "string", "enum": ["red", "green", "blue"]},
                    "default": ["red"]
                },
                "titledMulti": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 2,
                    "items": {"anyOf": [
                        {"const": "#FF0000", "title": "Red"},
                        {"const": "#00FF00", "title": "Green"}
                    ]},
                    "default": ["#FF0000"]
                }
            },
            "required": ["titledSingle"]
        }
    })
}

/// Assert the handler saw exactly one form elicitation, decoded into the
/// modelled variant for each shape, and that it re-encodes to what was sent.
fn assert_sep1330_form_intact(seen: &[RecordedElicitation]) {
    use crate::protocol::{ElicitRequestParams, PrimitiveSchemaDefinition};

    let [
        RecordedElicitation {
            params: ElicitRequestParams::Form(params),
            ..
        },
    ] = seen
    else {
        panic!("expected one form elicitation, got {seen:?}");
    };
    let properties = &params.requested_schema.properties;
    assert!(matches!(
        properties.get("untitledSingle"),
        Some(PrimitiveSchemaDefinition::SingleSelectEnum(_))
    ));
    match properties.get("titledSingle") {
        Some(PrimitiveSchemaDefinition::TitledSingleSelectEnum(schema)) => {
            let consts: Vec<&str> = schema.one_of.iter().map(|o| o.value.as_str()).collect();
            assert_eq!(consts, ["#FF0000", "#00FF00"]);
        }
        other => panic!("titledSingle decoded as {other:?}"),
    }
    match properties.get("legacyEnum") {
        Some(PrimitiveSchemaDefinition::LegacyTitledEnum(schema)) => {
            assert_eq!(schema.enum_names, ["Red", "Green"]);
        }
        other => panic!("legacyEnum decoded as {other:?}"),
    }
    match properties.get("untitledMulti") {
        Some(PrimitiveSchemaDefinition::MultiSelectEnum(schema)) => {
            assert_eq!((schema.min_items, schema.max_items), (Some(1), Some(2)));
        }
        other => panic!("untitledMulti decoded as {other:?}"),
    }
    match properties.get("titledMulti") {
        Some(PrimitiveSchemaDefinition::TitledMultiSelectEnum(schema)) => {
            assert_eq!(schema.items.any_of.len(), 2);
            assert_eq!((schema.min_items, schema.max_items), (Some(1), Some(2)));
        }
        other => panic!("titledMulti decoded as {other:?}"),
    }
    assert_eq!(
        serde_json::to_value(params).unwrap(),
        sep1330_form_params(),
        "the handler must receive the schema without loss"
    );
}

/// Before #1652, the titled multi-select failed to decode and the client
/// answered the whole `elicitation/create` with -32602 without calling the
/// handler; the titled single-select arrived as free text.
#[tokio::test]
async fn elicitation_create_delivers_every_sep1330_enum_shape_to_the_handler() {
    let transport = MockTransport::with_responses(vec![mock_initialize_response()]);
    let inject = transport.incoming_tx.clone();
    let outgoing = transport.outgoing.clone();
    let handler = RecordingElicitHandler::default();
    let seen = handler.seen.clone();
    let client = McpClient::builder()
        .with_elicitation()
        .connect(transport, handler)
        .await
        .unwrap();
    client.initialize("test-client", "1.0.0").await.unwrap();

    inject
        .send(
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 200,
                "method": "elicitation/create",
                "params": sep1330_form_params()
            })
            .to_string(),
        )
        .await
        .unwrap();

    let reply = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let reply = outgoing.lock().unwrap().iter().find_map(|message| {
                let frame: serde_json::Value = serde_json::from_str(message).unwrap();
                (frame["id"] == 200 && frame.get("method").is_none()).then_some(frame)
            });
            match reply {
                Some(frame) => return frame,
                None => tokio::task::yield_now().await,
            }
        }
    })
    .await
    .expect("no reply to the injected elicitation/create");

    assert_eq!(reply["result"]["action"], "accept", "{reply}");
    assert_sep1330_form_intact(&seen.lock().unwrap());
}

/// The same shapes inside a 2026-07-28 `input_required` result, which the
/// client fulfils through the same handler.
#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test]
async fn input_required_delivers_every_sep1330_enum_shape_to_the_handler() {
    let transport = MockTransport::with_responses(vec![
        final_discover_result(),
        serde_json::json!({
            "resultType": "input_required",
            "inputRequests": {"choose": {
                "method": "elicitation/create",
                "params": sep1330_form_params()
            }},
            "requestState": "opaque"
        }),
        serde_json::json!({
            "resultType": "complete",
            "content": [{"type": "text", "text": "chosen"}]
        }),
    ]);
    let outgoing = transport.outgoing.clone();
    let handler = RecordingElicitHandler::default();
    let seen = handler.seen.clone();
    let client = McpClient::builder()
        .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
        .with_elicitation()
        .connect(transport, handler)
        .await
        .unwrap();
    client.discover("test-client", "1.0.0").await.unwrap();

    let result = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        client.call_tool("choose", serde_json::json!({})),
    )
    .await
    .expect("call timed out")
    .unwrap();
    assert_eq!(result.all_text(), "chosen");
    assert_sep1330_form_intact(&seen.lock().unwrap());
    let frames = outbound_tool_calls(&outgoing);
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[1]["params"]["requestState"], "opaque");
    assert_eq!(
        frames[1]["params"]["inputResponses"],
        serde_json::json!({"choose": {"action": "accept"}})
    );
}

#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
mod input_resolution {
    use super::*;
    use crate::protocol::{ElicitAction, ElicitRequestParams, ElicitResult, TaskStatus};
    use serde_json::{Value, json};
    use std::future::Future;

    struct FrameTransport {
        incoming: mpsc::UnboundedReceiver<String>,
        outgoing: Option<mpsc::UnboundedSender<Value>>,
    }

    #[async_trait]
    impl ClientTransport for FrameTransport {
        async fn send(&mut self, message: &str) -> Result<()> {
            self.outgoing
                .as_ref()
                .expect("transport is open")
                .send(serde_json::from_str(message).expect("valid outgoing JSON"))
                .expect("peer is open");
            Ok(())
        }

        async fn recv(&mut self) -> Result<Option<String>> {
            Ok(self.incoming.recv().await)
        }

        fn is_connected(&self) -> bool {
            self.outgoing.is_some()
        }

        async fn close(&mut self) -> Result<()> {
            self.outgoing.take();
            Ok(())
        }
    }

    struct Peer {
        incoming: Option<mpsc::UnboundedSender<String>>,
        outgoing: mpsc::UnboundedReceiver<Value>,
    }

    async fn within<T>(future: impl Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(5), future)
            .await
            .expect("timed out waiting for input resolution")
    }

    impl Peer {
        async fn request(&mut self, method: &str) -> Value {
            let frame = within(self.outgoing.recv())
                .await
                .expect("expected a frame");
            assert_eq!(frame["method"], method, "{frame}");
            assert!(frame["id"].is_number(), "{frame}");
            frame
        }

        fn send(&self, frame: Value) {
            self.incoming
                .as_ref()
                .unwrap()
                .send(frame.to_string())
                .unwrap();
        }

        fn respond(&self, request: &Value, result: Value) {
            self.send(json!({"jsonrpc": "2.0", "id": request["id"], "result": result}));
        }

        async fn discover(&mut self, client: &McpClient) {
            let (result, ()) =
                tokio::join!(within(client.discover("test-client", "1.0.0")), async {
                    let discover = self.request("server/discover").await;
                    self.respond(&discover, final_discover_result());
                },);
            result.unwrap();
        }

        async fn list_tools(&mut self, client: &McpClient) {
            let (result, ()) = tokio::join!(within(client.list_tools()), async {
                let list = self.request("tools/list").await;
                self.respond(&list, json!({"resultType": "complete", "tools": []}));
            });
            result.unwrap();
        }

        fn assert_idle(&mut self) {
            assert!(matches!(
                self.outgoing.try_recv(),
                Err(mpsc::error::TryRecvError::Empty)
            ));
        }
    }

    async fn connect(handler: impl ClientHandler) -> (McpClient, Peer) {
        let (incoming_tx, incoming) = mpsc::unbounded_channel();
        let (outgoing, outgoing_rx) = mpsc::unbounded_channel();
        let transport = FrameTransport {
            incoming,
            outgoing: Some(outgoing),
        };
        let client = McpClient::builder()
            .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
            .disable_response_cache()
            .with_capabilities(elicitation_capabilities(false, true))
            .with_tasks()
            .connect(transport, handler)
            .await
            .unwrap();
        let mut peer = Peer {
            incoming: Some(incoming_tx),
            outgoing: outgoing_rx,
        };
        peer.discover(&client).await;
        (client, peer)
    }

    fn input_requests(keys: impl IntoIterator<Item = impl Into<String>>) -> Value {
        Value::Object(
            keys.into_iter()
                .map(|key| {
                    let key = key.into();
                    let request = json!({
                        "method": "elicitation/create",
                        "params": {"mode": "url", "message": key, "url": "https://example.com"}
                    });
                    (key, request)
                })
                .collect(),
        )
    }

    fn input_required(keys: impl IntoIterator<Item = impl Into<String>>) -> Value {
        json!({
            "resultType": "input_required",
            "inputRequests": input_requests(keys),
            "requestState": "opaque state"
        })
    }

    fn task_result(status: &str) -> Value {
        json!({
            "resultType": "complete",
            "taskId": "task-1",
            "status": status,
            "createdAt": "2026-07-28T00:00:00Z",
            "lastUpdatedAt": "2026-07-28T00:00:01Z",
            "ttlMs": null
        })
    }

    fn accept() -> ElicitResult {
        ElicitResult {
            action: ElicitAction::Accept,
            content: None,
            meta: None,
        }
    }

    fn start_tool(client: &Arc<McpClient>) -> JoinHandle<Result<CallToolResult>> {
        let client = Arc::clone(client);
        tokio::spawn(async move { client.call_tool("work", json!({})).await })
    }

    async fn finish_tool(peer: &mut Peer, expected: Value) {
        let retry = peer.request("tools/call").await;
        assert_eq!(retry["params"]["requestState"], "opaque state");
        assert_eq!(retry["params"]["inputResponses"], expected);
        peer.respond(&retry, json!({"resultType": "complete", "content": []}));
    }

    struct PendingElicitation {
        key: String,
        answer: oneshot::Sender<std::result::Result<ElicitResult, JsonRpcError>>,
        token: CancellationToken,
        finished: oneshot::Receiver<()>,
    }

    impl PendingElicitation {
        async fn assert_cancelled(self) {
            within(self.token.cancelled()).await;
            assert!(
                within(self.finished).await.is_err(),
                "handler must be dropped"
            );
            assert!(
                self.answer.send(Ok(accept())).is_err(),
                "late answer must be refused"
            );
        }
    }

    struct GatedHandler {
        started: mpsc::UnboundedSender<PendingElicitation>,
        notifications: mpsc::UnboundedSender<ServerNotification>,
    }

    #[async_trait]
    impl ClientHandler for GatedHandler {
        async fn handle_elicit(
            &self,
            params: ElicitRequestParams,
        ) -> std::result::Result<ElicitResult, JsonRpcError> {
            let ElicitRequestParams::FinalUrl(params) = params else {
                panic!("expected final URL elicitation");
            };
            assert!(self.current_request_id().is_none());
            let token = self.current_cancellation_token().expect("round token");
            let (answer, wait_for_answer) = oneshot::channel();
            let (finish, finished) = oneshot::channel();
            assert!(
                self.started
                    .send(PendingElicitation {
                        key: params.message,
                        answer,
                        token,
                        finished,
                    })
                    .is_ok()
            );

            let result = wait_for_answer.await;
            let _ = finish.send(());
            result.unwrap_or_else(|_| Err(JsonRpcError::internal_error("test dropped its answer")))
        }

        async fn on_notification(&self, notification: ServerNotification) {
            self.notifications.send(notification).unwrap();
        }
    }

    struct Host {
        started: mpsc::UnboundedReceiver<PendingElicitation>,
        notifications: mpsc::UnboundedReceiver<ServerNotification>,
    }

    impl Host {
        async fn connect() -> (Arc<McpClient>, Peer, Self) {
            let (started_tx, started) = mpsc::unbounded_channel();
            let (notifications_tx, notifications) = mpsc::unbounded_channel();
            let (client, peer) = connect(GatedHandler {
                started: started_tx,
                notifications: notifications_tx,
            })
            .await;
            (
                Arc::new(client),
                peer,
                Self {
                    started,
                    notifications,
                },
            )
        }

        async fn started(&mut self) -> PendingElicitation {
            within(self.started.recv())
                .await
                .expect("handler did not start")
        }
    }

    #[tokio::test]
    async fn waiting_for_a_key_allows_requests_and_notifications() {
        let (client, mut peer, mut host) = Host::connect().await;
        let call = start_tool(&client);
        let initial = peer.request("tools/call").await;
        peer.respond(&initial, input_required(["first"]));
        let input = host.started().await;

        peer.list_tools(&client).await;
        peer.send(json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"}));
        assert!(matches!(
            within(host.notifications.recv()).await,
            Some(ServerNotification::ToolsListChanged)
        ));
        peer.assert_idle();

        input.answer.send(Ok(accept())).unwrap();
        finish_tool(&mut peer, json!({"first": {"action": "accept"}})).await;
        within(call).await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn handler_can_request_tools_from_its_own_client() {
        struct ReentrantHandler(Arc<tokio::sync::OnceCell<std::sync::Weak<McpClient>>>);

        #[async_trait]
        impl ClientHandler for ReentrantHandler {
            async fn handle_elicit(
                &self,
                _: ElicitRequestParams,
            ) -> std::result::Result<ElicitResult, JsonRpcError> {
                let client = self.0.get().unwrap().upgrade().unwrap();
                client
                    .list_tools()
                    .await
                    .map_err(|error| JsonRpcError::internal_error(error.to_string()))?;
                Ok(accept())
            }
        }

        let cell = Arc::new(tokio::sync::OnceCell::new());
        let (client, mut peer) = connect(ReentrantHandler(cell.clone())).await;
        let client = Arc::new(client);
        cell.set(Arc::downgrade(&client)).unwrap();
        let call = start_tool(&client);
        let initial = peer.request("tools/call").await;
        peer.respond(&initial, input_required(["first"]));
        let nested = peer.request("tools/list").await;
        assert_ne!(initial["id"], nested["id"]);
        peer.respond(&nested, json!({"resultType": "complete", "tools": []}));
        finish_tool(&mut peer, json!({"first": {"action": "accept"}})).await;
        within(call).await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn keys_overlap_with_a_bounded_window_and_keep_their_responses() {
        const WINDOW: usize = 16;
        let (client, mut peer, mut host) = Host::connect().await;
        let call = start_tool(&client);
        let initial = peer.request("tools/call").await;
        let keys = (0..=WINDOW)
            .map(|index| format!("{index:02}"))
            .collect::<Vec<_>>();
        peer.respond(&initial, input_required(keys.clone()));

        let mut active = Vec::new();
        for _ in 0..WINDOW {
            active.push(host.started().await);
        }
        assert!(matches!(
            host.started.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
        let first_finished = active.pop().unwrap();
        let expected: serde_json::Map<String, Value> = keys
            .into_iter()
            .map(|key| {
                let action = if key == first_finished.key {
                    "decline"
                } else {
                    "accept"
                };
                (key, json!({"action": action}))
            })
            .collect();
        first_finished
            .answer
            .send(Ok(ElicitResult {
                action: ElicitAction::Decline,
                ..accept()
            }))
            .unwrap();
        let last_started = host.started().await;
        peer.assert_idle();

        last_started.answer.send(Ok(accept())).unwrap();
        for input in active.into_iter().rev() {
            input.answer.send(Ok(accept())).unwrap();
        }
        finish_tool(&mut peer, Value::Object(expected)).await;
        within(call).await.unwrap().unwrap();
        peer.assert_idle();
    }

    #[tokio::test]
    async fn prompt_and_resource_retries_send_the_keyed_answer() {
        let (client, mut peer, mut host) = Host::connect().await;
        tokio::join!(
            within(async {
                client.get_prompt("prompt", None).await.unwrap();
                client.read_resource("file:///resource").await.unwrap();
            }),
            async {
                for (method, complete) in [
                    (
                        "prompts/get",
                        json!({"resultType": "complete", "messages": []}),
                    ),
                    (
                        "resources/read",
                        json!({"resultType": "complete", "contents": []}),
                    ),
                ] {
                    let initial = peer.request(method).await;
                    peer.respond(&initial, input_required(["approval"]));
                    host.started().await.answer.send(Ok(accept())).unwrap();

                    let retry = peer.request(method).await;
                    assert_ne!(retry["id"], initial["id"]);
                    assert_eq!(retry["params"]["requestState"], "opaque state");
                    assert_eq!(
                        retry["params"]["inputResponses"],
                        json!({"approval": {"action": "accept"}})
                    );
                    peer.respond(&retry, complete);
                }
            },
        );
    }

    #[tokio::test]
    async fn a_key_error_cancels_its_siblings_without_a_partial_retry() {
        let (client, mut peer, mut host) = Host::connect().await;
        let call = start_tool(&client);
        let initial = peer.request("tools/call").await;
        peer.respond(&initial, input_required(["success", "failure", "pending"]));
        let mut started = HashMap::new();
        for _ in 0..3 {
            let input = host.started().await;
            started.insert(input.key.clone(), input);
        }
        let success = started.remove("success").unwrap();
        success.answer.send(Ok(accept())).unwrap();
        within(success.finished).await.unwrap();

        started
            .remove("failure")
            .unwrap()
            .answer
            .send(Err(JsonRpcError::internal_error("input failed")))
            .unwrap();
        let pending = started.remove("pending").unwrap();
        pending.assert_cancelled().await;
        assert!(matches!(
            within(call).await.unwrap(),
            Err(Error::JsonRpc(error)) if error.message == "input failed"
        ));

        peer.list_tools(&client).await;
        peer.assert_idle();
    }

    #[tokio::test]
    async fn task_wait_sends_a_keyed_update_before_resuming_polling() {
        let (client, mut peer, mut host) = Host::connect().await;
        let call = tokio::spawn(async move { client.task_wait("task-1").await });
        let get = peer.request("tasks/get").await;
        assert_eq!(get["params"]["taskId"], "task-1");
        let mut response = task_result("input_required");
        response["inputRequests"] = input_requests(["approval"]);
        peer.respond(&get, response);
        host.started().await.answer.send(Ok(accept())).unwrap();

        let update = peer.request("tasks/update").await;
        assert_eq!(update["params"]["taskId"], "task-1");
        assert_eq!(
            update["params"]["inputResponses"],
            json!({"approval": {"action": "accept"}})
        );
        peer.respond(&update, json!({"resultType": "complete"}));
        let next_get = peer.request("tasks/get").await;
        assert_eq!(next_get["params"]["taskId"], "task-1");
        let mut completed = task_result("completed");
        completed["result"] = json!({"resultType": "complete", "content": []});
        peer.respond(&next_get, completed);
        assert_eq!(
            within(call).await.unwrap().unwrap().status,
            TaskStatus::Completed
        );
    }

    #[derive(Clone, Copy, Debug)]
    enum CancelBy {
        Shutdown,
        TransportClose,
        Reset,
        CallerDrop,
        LoopAbort,
    }

    async fn cancels_active_input(trigger: CancelBy) {
        let (client, mut peer, mut host) = Host::connect().await;
        let waiting_client = Arc::clone(&client);
        let call = tokio::spawn(async move { waiting_client.task_wait("task-1").await });
        let get = peer.request("tasks/get").await;
        let mut response = task_result("input_required");
        response["inputRequests"] = input_requests(["approval"]);
        peer.respond(&get, response);
        let input = host.started().await;

        match trigger {
            // Public shutdown consumes the client. Send the same command
            // while task_wait still holds its borrow.
            CancelBy::Shutdown => client
                .session
                .command_tx
                .send(LoopCommand::Shutdown)
                .await
                .unwrap(),
            CancelBy::TransportClose => drop(peer.incoming.take()),
            CancelBy::Reset => within(client.session.reset_transport(false)).await.unwrap(),
            CancelBy::CallerDrop => call.abort(),
            CancelBy::LoopAbort => client.task.as_ref().unwrap().abort(),
        }
        input.assert_cancelled().await;
        let result = within(call).await;
        match trigger {
            CancelBy::CallerDrop => assert!(result.unwrap_err().is_cancelled()),
            _ => assert!(matches!(
                result.unwrap(), Err(Error::Transport(message)) if message == "Input resolution stopped"
            )),
        }
        match trigger {
            CancelBy::Shutdown | CancelBy::TransportClose | CancelBy::LoopAbort => {
                assert_eq!(within(peer.outgoing.recv()).await, None);
            }
            CancelBy::Reset | CancelBy::CallerDrop => {
                if matches!(trigger, CancelBy::Reset) {
                    peer.discover(&client).await;
                }
                peer.list_tools(&client).await;
                peer.assert_idle();
            }
        }
    }

    #[tokio::test]
    async fn shutdown_cancels_active_inputs() {
        cancels_active_input(CancelBy::Shutdown).await;
    }

    #[tokio::test]
    async fn transport_close_cancels_active_inputs() {
        cancels_active_input(CancelBy::TransportClose).await;
    }

    #[tokio::test]
    async fn reset_cancels_active_inputs() {
        cancels_active_input(CancelBy::Reset).await;
    }

    #[tokio::test]
    async fn dropping_the_caller_cancels_active_inputs() {
        cancels_active_input(CancelBy::CallerDrop).await;
    }

    #[tokio::test]
    async fn dropping_one_caller_leaves_other_rounds_active() {
        let (client, mut peer, mut host) = Host::connect().await;
        let first = start_tool(&client);
        let initial = peer.request("tools/call").await;
        peer.respond(&initial, input_required(["abandoned"]));
        let abandoned = host.started().await;

        let second = start_tool(&client);
        let initial = peer.request("tools/call").await;
        peer.respond(&initial, input_required(["kept"]));
        let kept = host.started().await;

        first.abort();
        abandoned.assert_cancelled().await;
        assert!(within(first).await.unwrap_err().is_cancelled());
        assert!(!kept.token.is_cancelled());
        kept.answer.send(Ok(accept())).unwrap();
        finish_tool(&mut peer, json!({"kept": {"action": "accept"}})).await;
        within(second).await.unwrap().unwrap();
        peer.assert_idle();
    }

    #[tokio::test]
    async fn aborting_the_loop_cancels_active_inputs() {
        cancels_active_input(CancelBy::LoopAbort).await;
    }

    #[tokio::test]
    async fn an_answer_from_before_reset_cannot_reach_the_new_generation() {
        let (client, mut peer, mut host) = Host::connect().await;
        let mut call = std::pin::pin!(client.call_tool("work", json!({})));
        let input = tokio::select! {
            result = &mut call => panic!("tool must wait for input: {result:?}"),
            input = async {
                let initial = peer.request("tools/call").await;
                peer.respond(&initial, input_required(["first"]));
                host.started().await
            } => input,
        };
        // Keep the caller paused while the worker returns the answer and the
        // loop switches generation. The next poll would otherwise retry it.
        input.answer.send(Ok(accept())).unwrap();
        within(input.finished).await.unwrap();
        within(client.session.reset_transport(false)).await.unwrap();
        peer.discover(&client).await;

        assert!(matches!(
            within(call).await,
            Err(Error::Transport(message)) if message == "Session expired before the request was sent"
        ));
        peer.list_tools(&client).await;
        peer.assert_idle();
    }
}

// =========================================================================
// Commands queued while the message loop exits
// =========================================================================

/// A transport whose every send fails, which ends the message loop.
struct FailingSendTransport;

#[async_trait]
impl ClientTransport for FailingSendTransport {
    async fn send(&mut self, _message: &str) -> Result<()> {
        Err(Error::Transport("send failed".to_string()))
    }

    async fn recv(&mut self) -> Result<Option<String>> {
        std::future::pending().await
    }

    fn is_connected(&self) -> bool {
        true
    }

    async fn close(&mut self) -> Result<()> {
        Ok(())
    }
}

/// A command whose queue slot was taken before the loop exited, and which is
/// written after, still has its reply channel released. Without that,
/// `end_abandoned_session` after a failed `initialize` could wait forever.
#[tokio::test]
async fn a_command_queued_while_the_loop_exits_is_released() {
    let client = McpClient::builder()
        .connect_simple(FailingSendTransport)
        .await
        .unwrap();
    let permit = client
        .session
        .command_tx
        .clone()
        .reserve_owned()
        .await
        .unwrap();

    let failed: Result<serde_json::Value> =
        client.send_request("ping", &serde_json::json!({})).await;
    assert!(failed.is_err());
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        client.session.command_tx.closed(),
    )
    .await
    .expect("the message loop stops accepting commands");

    let (done_tx, done_rx) = oneshot::channel();
    permit.send(LoopCommand::ResetSession {
        end_on_server: true,
        done_tx,
    });
    let released = tokio::time::timeout(std::time::Duration::from_secs(5), done_rx)
        .await
        .expect("a command queued while the loop exited is released");
    assert!(
        released.is_err(),
        "the exited loop does not run the command"
    );
}

// #1644: every `list_all_*` walk is bounded by `max_list_pages`.

/// A `tools/list` page with one tool per name and an optional next cursor.
fn named_tools_page(names: &[&str], next: Option<&str>) -> serde_json::Value {
    let tools: Vec<serde_json::Value> = names
        .iter()
        .map(|name| {
            serde_json::json!({
                "name": name,
                "inputSchema": { "type": "object", "properties": {} }
            })
        })
        .collect();
    let mut page = serde_json::json!({ "tools": tools });
    if let Some(next) = next {
        page["nextCursor"] = next.into();
    }
    page
}

/// Connect an initialized client with the given page budget.
async fn paged_client(transport: MockTransport, max_pages: usize) -> McpClient {
    let client = McpClient::builder()
        .max_list_pages(max_pages)
        .connect_simple(transport)
        .await
        .unwrap();
    client.initialize("test-client", "1.0.0").await.unwrap();
    client
}

/// The `params.cursor` of every outgoing request for `method`, in order.
fn sent_cursors(outgoing: &Arc<Mutex<Vec<String>>>, method: &str) -> Vec<Option<String>> {
    outgoing
        .lock()
        .unwrap()
        .iter()
        .filter_map(|message| serde_json::from_str::<serde_json::Value>(message).ok())
        .filter(|message| message["method"] == method)
        .map(|message| message["params"]["cursor"].as_str().map(str::to_string))
        .collect()
}

fn assert_page_limit(err: Error, method: &str, limit: usize) {
    match err {
        Error::ListPageLimitExceeded {
            method: got_method,
            limit: got_limit,
        } => {
            assert_eq!(got_method, method);
            assert_eq!(got_limit, limit);
        }
        other => panic!("expected ListPageLimitExceeded, got {other}"),
    }
}

#[test]
fn list_page_budget_defaults_and_normalizes_zero() {
    assert_eq!(
        McpClientBuilder::new().max_list_pages,
        DEFAULT_MAX_LIST_PAGES
    );
    assert_eq!(DEFAULT_MAX_LIST_PAGES, 1000);
    assert_eq!(McpClientBuilder::new().max_list_pages(0).max_list_pages, 1);
    assert_eq!(McpClientBuilder::new().max_list_pages(7).max_list_pages, 7);
}

#[tokio::test]
async fn list_all_stops_a_repeated_cursor_at_the_page_budget() {
    let mut replies = vec![mock_initialize_response()];
    replies.extend((0..10).map(|_| named_tools_page(&["loop"], Some("same"))));
    let transport = MockTransport::with_responses(replies);
    let outgoing = transport.outgoing.clone();
    let client = paged_client(transport, 3).await;

    let err = client.list_all_tools().await.unwrap_err();
    assert_page_limit(err, "tools/list", 3);
    assert_eq!(
        sent_cursors(&outgoing, "tools/list"),
        vec![None, Some("same".to_string()), Some("same".to_string())],
        "a repeated cursor is followed, and only the budget ends the walk"
    );
}

#[tokio::test]
async fn list_all_follows_an_empty_string_cursor() {
    let transport = MockTransport::with_responses(vec![
        mock_initialize_response(),
        named_tools_page(&["first"], Some("")),
        named_tools_page(&["second"], None),
    ]);
    let outgoing = transport.outgoing.clone();
    let client = paged_client(transport, 5).await;

    let tools = client.list_all_tools().await.unwrap();
    let names: Vec<_> = tools.iter().map(|tool| tool.name.as_str()).collect();
    assert_eq!(names, ["first", "second"]);
    assert_eq!(
        sent_cursors(&outgoing, "tools/list"),
        vec![None, Some(String::new())],
        "an empty cursor is a valid opaque cursor, not the end of the list"
    );
}

#[tokio::test]
async fn list_all_stops_an_empty_string_cursor_loop_at_the_page_budget() {
    let mut replies = vec![mock_initialize_response()];
    replies.extend((0..10).map(|_| named_tools_page(&["loop"], Some(""))));
    let transport = MockTransport::with_responses(replies);
    let outgoing = transport.outgoing.clone();
    let client = paged_client(transport, 4).await;

    let err = client.list_all_tools().await.unwrap_err();
    assert_page_limit(err, "tools/list", 4);
    assert_eq!(sent_cursors(&outgoing, "tools/list").len(), 4);
}

#[tokio::test]
async fn list_all_stops_ever_changing_cursors_at_the_page_budget() {
    let mut replies = vec![mock_initialize_response()];
    for page in 0..10 {
        let next = format!("cursor-{page}");
        replies.push(named_tools_page(&["tool"], Some(&next)));
    }
    let transport = MockTransport::with_responses(replies);
    let outgoing = transport.outgoing.clone();
    let client = paged_client(transport, 4).await;

    let err = client.list_all_tools().await.unwrap_err();
    assert_page_limit(err, "tools/list", 4);
    assert_eq!(
        sent_cursors(&outgoing, "tools/list"),
        vec![
            None,
            Some("cursor-0".to_string()),
            Some("cursor-1".to_string()),
            Some("cursor-2".to_string()),
        ],
        "distinct cursors are all followed until the budget is spent"
    );
}

#[tokio::test]
async fn list_all_counts_zero_item_pages_against_the_budget() {
    // Within budget: empty pages are followed and contribute nothing.
    let transport = MockTransport::with_responses(vec![
        mock_initialize_response(),
        named_tools_page(&[], Some("a")),
        named_tools_page(&[], Some("b")),
        named_tools_page(&["only"], None),
    ]);
    let client = paged_client(transport, 3).await;
    let tools = client.list_all_tools().await.unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "only");

    // Over budget: a server sending only empty pages is still stopped.
    let mut replies = vec![mock_initialize_response()];
    replies.extend((0..10).map(|page| named_tools_page(&[], Some(&format!("e{page}")))));
    let transport = MockTransport::with_responses(replies);
    let outgoing = transport.outgoing.clone();
    let client = paged_client(transport, 3).await;
    let err = client.list_all_tools().await.unwrap_err();
    assert_page_limit(err, "tools/list", 3);
    assert_eq!(sent_cursors(&outgoing, "tools/list").len(), 3);
}

#[tokio::test]
async fn list_all_succeeds_when_the_last_page_is_exactly_the_budget() {
    let pages = || {
        vec![
            mock_initialize_response(),
            named_tools_page(&["a"], Some("1")),
            named_tools_page(&["b"], Some("2")),
            named_tools_page(&["c"], None),
        ]
    };

    let transport = MockTransport::with_responses(pages());
    let outgoing = transport.outgoing.clone();
    let client = paged_client(transport, 3).await;
    let tools = client.list_all_tools().await.unwrap();
    let names: Vec<_> = tools.iter().map(|tool| tool.name.as_str()).collect();
    assert_eq!(names, ["a", "b", "c"]);
    assert_eq!(sent_cursors(&outgoing, "tools/list").len(), 3);

    let client = paged_client(MockTransport::with_responses(pages()), 3).await;
    let listed = client.list_all_tools_with_cache_hints().await.unwrap();
    assert_eq!(listed.items.len(), 3);
    assert_eq!(listed.ttl_ms, None);
    assert_eq!(listed.cache_scope, None);
}

#[tokio::test]
async fn list_all_fails_one_page_over_the_budget_without_a_partial_result() {
    let transport = MockTransport::with_responses(vec![
        mock_initialize_response(),
        named_tools_page(&["a"], Some("1")),
        named_tools_page(&["b"], Some("2")),
        named_tools_page(&["c"], Some("3")),
        named_tools_page(&["d"], None),
    ]);
    let outgoing = transport.outgoing.clone();
    let client = paged_client(transport, 3).await;

    let err = client.list_all_tools().await.unwrap_err();
    let message = err.to_string();
    assert!(message.contains("tools/list"), "{message}");
    assert!(message.contains("3 pages"), "{message}");
    assert!(message.contains("max_list_pages"), "{message}");
    assert_page_limit(err, "tools/list", 3);
    assert_eq!(
        sent_cursors(&outgoing, "tools/list").len(),
        3,
        "the fourth page is never requested"
    );
}

/// Every list family, in both its item-only and cache-hint form, shares the
/// budget and names its own method in the error.
#[tokio::test]
async fn every_list_all_helper_enforces_the_page_budget() {
    // One page shape that deserializes as any list result.
    let endless = serde_json::json!({
        "tools": [],
        "resources": [],
        "resourceTemplates": [],
        "prompts": [],
        "skills": [],
        "nextCursor": "more"
    });
    let mut replies = vec![mock_initialize_response()];
    // Ten helpers, two pages each before the budget of two is spent.
    replies.extend((0..20).map(|_| endless.clone()));
    let client = paged_client(MockTransport::with_responses(replies), 2).await;

    assert_page_limit(client.list_all_tools().await.unwrap_err(), "tools/list", 2);
    assert_page_limit(
        client.list_all_tools_with_cache_hints().await.unwrap_err(),
        "tools/list",
        2,
    );
    assert_page_limit(
        client.list_all_resources().await.unwrap_err(),
        "resources/list",
        2,
    );
    assert_page_limit(
        client
            .list_all_resources_with_cache_hints()
            .await
            .unwrap_err(),
        "resources/list",
        2,
    );
    assert_page_limit(
        client.list_all_resource_templates().await.unwrap_err(),
        "resources/templates/list",
        2,
    );
    assert_page_limit(
        client
            .list_all_resource_templates_with_cache_hints()
            .await
            .unwrap_err(),
        "resources/templates/list",
        2,
    );
    assert_page_limit(
        client.list_all_prompts().await.unwrap_err(),
        "prompts/list",
        2,
    );
    assert_page_limit(
        client
            .list_all_prompts_with_cache_hints()
            .await
            .unwrap_err(),
        "prompts/list",
        2,
    );
    assert_page_limit(
        client.list_all_skills().await.unwrap_err(),
        "skills/list",
        2,
    );
    assert_page_limit(
        client.list_all_skills_with_cache_hints().await.unwrap_err(),
        "skills/list",
        2,
    );
}

/// On 2026-07-28 a repeated cursor can be answered from the response cache
/// without a request; those pages still count against the budget.
#[cfg(any(feature = "protocol-2026-07-28", feature = "stateless"))]
#[tokio::test(start_paused = true)]
async fn cached_pages_count_against_the_page_budget() {
    bounded(async {
        let transport = MockTransport::with_responses(vec![
            final_discover_result(),
            tools_page("first", Some("same"), Some(60_000), Some("public")),
            tools_page("looping", Some("same"), Some(60_000), Some("public")),
        ]);
        let outgoing = transport.outgoing.clone();
        let client = McpClient::builder()
            .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
            .max_list_pages(5)
            .connect_simple(transport)
            .await
            .unwrap();
        client.discover("test-client", "1.0.0").await.unwrap();

        let err = client.list_all_tools_with_cache_hints().await.unwrap_err();
        assert_page_limit(err, "tools/list", 5);
        assert_eq!(
            sent_cursors(&outgoing, "tools/list"),
            vec![None, Some("same".to_string())],
            "pages after the second come from the cache"
        );
    })
    .await;
}

/// A server cannot supply the client's delivery record: a record in a
/// server's error data is removed, and the error reads as rejected (#1730).
#[tokio::test]
async fn a_server_cannot_supply_a_delivery_record() {
    let spoofed = JsonRpcError {
        code: -32000,
        message: "nope".to_string(),
        data: Some(serde_json::json!({
            crate::error::DELIVERY_DATA_KEY: {"delivery": "notSent", "httpStatus": 404},
            "keep": 1,
        })),
    };
    let transport = MockTransport::with_replies(vec![
        MockReply::Result(mock_initialize_response()),
        MockReply::Error(spoofed),
    ]);
    let client = McpClient::builder()
        .connect_simple(transport)
        .await
        .unwrap();
    client.initialize("test-client", "1.0.0").await.unwrap();

    let error = client.ping().await.unwrap_err();
    assert_eq!(error.delivery(), Some(crate::error::Delivery::Rejected));
    assert_eq!(error.http_status(), None);
    assert!(!error.is_session_lost());
    let Error::JsonRpc(error) = error else {
        panic!("expected the server's JSON-RPC error");
    };
    assert_eq!(error.data, Some(serde_json::json!({"keep": 1})));
}

/// A stdio server that exits leaves the request it was handling with an
/// open outcome, and every later request unsent (#1730).
#[cfg(unix)]
#[tokio::test]
async fn a_stdio_child_exit_leaves_in_flight_unknown_and_later_requests_unsent() {
    // Answer initialize (id 1), read the initialized notification and the
    // next request, then exit without answering it.
    let script = r#"read l; printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-11-25","capabilities":{},"serverInfo":{"name":"s","version":"0"}}}'; read l; read l; exit 0"#;
    let transport = crate::client::StdioClientTransport::spawn("sh", &["-c", script])
        .await
        .unwrap();
    let client = McpClient::connect(transport).await.unwrap();
    client.initialize("test-client", "1.0.0").await.unwrap();

    let in_flight = tokio::time::timeout(std::time::Duration::from_secs(5), client.ping())
        .await
        .expect("the exit wakes the pending request")
        .unwrap_err();
    assert_eq!(
        in_flight.delivery(),
        Some(crate::error::Delivery::Unknown),
        "{in_flight}"
    );
    assert!(in_flight.is_session_lost());

    let later = client.ping().await.unwrap_err();
    assert_eq!(
        later.delivery(),
        Some(crate::error::Delivery::NotSent),
        "{later}"
    );
    assert!(later.is_session_lost());
}

/// Session loss during the subscription replay fails the recovery, as a
/// failed handshake does, and keeps the tracked set for a later replay
/// (#1731).
#[tokio::test]
async fn session_loss_during_the_subscription_replay_fails_the_recovery() {
    use serde_json::json;

    let transport = MockTransport::with_replies(vec![
        MockReply::Result(mock_initialize_response()),
        MockReply::Result(json!({})),
        MockReply::Result(json!({})),
        MockReply::Error(JsonRpcError::session_not_found()),
        MockReply::Result(mock_initialize_response()),
        MockReply::Error(JsonRpcError::session_not_found()),
    ]);
    let outgoing = transport.outgoing.clone();
    let mut client = McpClient::builder()
        .connect_simple(transport)
        .await
        .unwrap();
    client.supports_session_recovery = true;
    client.initialize("test-client", "1.0.0").await.unwrap();
    client.subscribe_resource("file:///b").await.unwrap();
    client.subscribe_resource("file:///a").await.unwrap();

    let result = client.list_resources().await;
    assert!(result.is_err(), "{result:?}");
    assert_eq!(
        client.subscriptions(),
        ["file:///a", "file:///b"],
        "a failed replay drops nothing"
    );

    let sent: Vec<_> = outgoing
        .lock()
        .unwrap()
        .iter()
        .map(|message| serde_json::from_str::<serde_json::Value>(message).unwrap())
        .collect();
    let methods: Vec<_> = sent.iter().map(|m| m["method"].clone()).collect();
    assert_eq!(
        methods,
        [
            "initialize",
            "notifications/initialized",
            "resources/subscribe",
            "resources/subscribe",
            "resources/list",
            "initialize",
            "notifications/initialized",
            "resources/subscribe",
        ],
        "the replay stops at the first session loss"
    );
    assert_eq!(
        sent[7]["params"]["uri"], "file:///a",
        "replayed in URI order"
    );
}

/// A transport whose first write blocks until released and then fails.
struct StallingTransport {
    release: Arc<tokio::sync::Notify>,
}

#[async_trait]
impl ClientTransport for StallingTransport {
    async fn send(&mut self, _message: &str) -> Result<()> {
        self.release.notified().await;
        Err(Error::Transport("broken pipe".into()))
    }

    async fn recv(&mut self) -> Result<Option<String>> {
        std::future::pending().await
    }

    fn is_connected(&self) -> bool {
        true
    }

    async fn close(&mut self) -> Result<()> {
        Ok(())
    }
}

/// A request still queued when the message loop stops was never written, so
/// it fails as not sent. The request whose write failed may have been
/// delivered, so its outcome stays unknown (#1730).
#[tokio::test]
async fn a_request_queued_behind_a_failed_write_is_not_sent() {
    let release = Arc::new(tokio::sync::Notify::new());
    let client = Arc::new(
        McpClient::connect(StallingTransport {
            release: release.clone(),
        })
        .await
        .unwrap(),
    );

    let written = tokio::spawn({
        let client = client.clone();
        async move {
            client
                .request::<_, serde_json::Value>("first", &serde_json::json!({}))
                .await
        }
    });
    tokio::task::yield_now().await;
    let queued = tokio::spawn({
        let client = client.clone();
        async move {
            client
                .request::<_, serde_json::Value>("second", &serde_json::json!({}))
                .await
        }
    });
    tokio::task::yield_now().await;
    release.notify_one();

    let written = written.await.unwrap().unwrap_err();
    assert_eq!(written.delivery(), Some(Delivery::Unknown), "{written:?}");
    let queued = queued.await.unwrap().unwrap_err();
    assert_eq!(queued.delivery(), Some(Delivery::NotSent), "{queued:?}");
}

#[tokio::test]
async fn an_inline_http_answer_only_classifies_its_own_waiter() {
    let mut pending = HashMap::new();
    let mut add_request = |id| {
        let (response_tx, response_rx) = oneshot::channel();
        pending.insert(
            RequestId::Number(id),
            PendingRequest {
                method: "ping".to_string(),
                response_tx,
                acknowledgment_tx: None,
            },
        );
        response_rx
    };
    let other_waiter = add_request(1);
    let answered_waiter = add_request(2);

    let message = "server returned HTTP 401 Unauthorized";
    let error = Error::JsonRpc(
        JsonRpcError::connection_closed(message).with_delivery(Delivery::Rejected, Some(401)),
    );
    fail_pending_after_send_error(&mut pending, &RequestId::Number(2), error);

    let error = answered_waiter.await.unwrap().unwrap_err();
    assert_eq!(error.delivery(), Some(Delivery::Rejected));
    assert_eq!(error.http_status(), Some(401));
    assert!(!error.is_session_lost());

    let error = other_waiter.await.unwrap().unwrap_err();
    assert_eq!(error.delivery(), Some(Delivery::Unknown));
    assert_eq!(error.http_status(), None);
    assert!(error.is_session_lost());
    assert_eq!(
        error.to_string(),
        format!("Transport error: Transport error: Transport error: {message}")
    );
}

// =========================================================================
// Events received before a session failure (#1774)
// =========================================================================

/// The order in which the client handled a backlog and a session reset.
type HandlingOrder = Arc<Mutex<Vec<&'static str>>>;

struct BacklogHandler(HandlingOrder);

#[async_trait]
impl ClientHandler for BacklogHandler {
    async fn on_notification(&self, notification: ServerNotification) {
        self.0.lock().unwrap().push(match notification {
            ServerNotification::ToolsListChanged => "tools",
            ServerNotification::ResourcesListChanged => "resources",
            ServerNotification::PromptsListChanged => "prompts",
            _ => "other",
        });
    }
}

/// A session transport that reports its failure while the message loop is
/// already waiting: the first `has_pending_session_failure` call, made
/// before the loop waits, answers `false`, and every later one `true` until
/// the failure has been returned. A reset discards the backlog, as the HTTP
/// transport's does.
struct LateFailureTransport {
    backlog: std::collections::VecDeque<String>,
    hook_calls: std::sync::atomic::AtomicUsize,
    failure_returned: bool,
    recovery: bool,
    order: HandlingOrder,
}

#[async_trait]
impl ClientTransport for LateFailureTransport {
    async fn send(&mut self, _message: &str) -> Result<()> {
        Ok(())
    }

    async fn recv(&mut self) -> Result<Option<String>> {
        if self.failure_returned || self.hook_calls.load(Ordering::Acquire) < 2 {
            return std::future::pending().await;
        }
        match self.backlog.pop_front() {
            Some(message) => Ok(Some(message)),
            None => {
                self.failure_returned = true;
                Err(Error::SessionExpired)
            }
        }
    }

    fn has_pending_session_failure(&self) -> bool {
        !self.failure_returned && self.hook_calls.fetch_add(1, Ordering::AcqRel) >= 1
    }

    fn is_connected(&self) -> bool {
        true
    }

    async fn close(&mut self) -> Result<()> {
        Ok(())
    }

    async fn reset_session(&mut self) {
        self.backlog.clear();
        self.order.lock().unwrap().push("reset");
    }

    fn supports_session_recovery(&self) -> bool {
        self.recovery
    }
}

/// A command the loop takes off its queue in the same wait in which the
/// transport reports a session failure runs after the backlog and the
/// failure, not ahead of them.
#[tokio::test]
async fn a_command_taken_as_the_session_fails_waits_for_the_backlog() {
    let order = HandlingOrder::default();
    let transport = LateFailureTransport {
        backlog: ["tools", "resources", "prompts"]
            .into_iter()
            .map(|kind| {
                format!(r#"{{"jsonrpc":"2.0","method":"notifications/{kind}/list_changed"}}"#)
            })
            .collect(),
        hook_calls: std::sync::atomic::AtomicUsize::new(0),
        failure_returned: false,
        recovery: true,
        order: order.clone(),
    };
    let client = McpClient::connect_with_handler(transport, BacklogHandler(order.clone()))
        .await
        .unwrap();
    let (done_tx, done_rx) = oneshot::channel();
    client
        .session
        .command_tx
        .try_send(LoopCommand::ResetSession {
            end_on_server: false,
            done_tx,
        })
        .ok()
        .unwrap();

    tokio::time::timeout(Duration::from_secs(5), done_rx)
        .await
        .expect("the deferred reset runs once the backlog is handled")
        .unwrap();
    assert_eq!(
        *order.lock().unwrap(),
        ["tools", "resources", "prompts", "reset"]
    );
}

/// A request deferred when the session failed, on a transport that cannot
/// recover, never went on the wire. Its caller is told so, as callers of
/// commands still in the queue are.
#[tokio::test]
async fn a_deferred_request_reports_not_sent_when_the_session_cannot_recover() {
    let transport = LateFailureTransport {
        backlog: Default::default(),
        hook_calls: std::sync::atomic::AtomicUsize::new(0),
        failure_returned: false,
        recovery: false,
        order: HandlingOrder::default(),
    };
    let client = McpClient::connect(transport).await.unwrap();

    let error = tokio::time::timeout(
        Duration::from_secs(5),
        client.request::<_, serde_json::Value>("deferred", &serde_json::json!({})),
    )
    .await
    .expect("the deferred request is released")
    .unwrap_err();
    assert_eq!(error.delivery(), Some(Delivery::NotSent), "{error:?}");
}

/// What a send does once the scripted session has failed.
#[derive(Clone, Copy)]
enum SendAfterFailure {
    Error,
    Hang,
    Record,
}

/// A session transport whose session fails after the client's request went
/// out, holding a backlog that answers that request.
struct FailedSessionTransport {
    failed: Arc<AtomicBool>,
    /// Fail the session as the client's request is sent.
    fail_on_request: bool,
    /// Frames delivered once the request is out, while the session is up.
    before_failure: std::collections::VecDeque<String>,
    /// Frames received before the failure and still queued when it happens.
    /// `REQUEST_ID` stands for the id of the client's request.
    backlog: std::collections::VecDeque<String>,
    send_after_failure: SendAfterFailure,
    request_id: Option<serde_json::Value>,
    failure_returned: bool,
    recovery: bool,
    /// Frames sent after the failure, under [`SendAfterFailure::Record`].
    sent_after_failure: Arc<Mutex<Vec<serde_json::Value>>>,
}

#[async_trait]
impl ClientTransport for FailedSessionTransport {
    async fn send(&mut self, message: &str) -> Result<()> {
        if self.failed.load(Ordering::Acquire) {
            return match self.send_after_failure {
                SendAfterFailure::Error => Err(Error::Transport("session ended".to_string())),
                SendAfterFailure::Hang => std::future::pending().await,
                SendAfterFailure::Record => {
                    let frame = serde_json::from_str(message)?;
                    self.sent_after_failure.lock().unwrap().push(frame);
                    Ok(())
                }
            };
        }
        let frame: serde_json::Value = serde_json::from_str(message)?;
        if frame.get("method").is_some() && frame.get("id").is_some() {
            self.request_id = Some(frame["id"].clone());
            if self.fail_on_request {
                self.failed.store(true, Ordering::Release);
            }
        }
        Ok(())
    }

    async fn recv(&mut self) -> Result<Option<String>> {
        let Some(request_id) = &self.request_id else {
            return std::future::pending().await;
        };
        if self.failure_returned {
            return std::future::pending().await;
        }
        if !self.failed.load(Ordering::Acquire) {
            return match self.before_failure.pop_front() {
                Some(frame) => Ok(Some(frame)),
                None => std::future::pending().await,
            };
        }
        match self.backlog.pop_front() {
            Some(frame) => Ok(Some(frame.replace("REQUEST_ID", &request_id.to_string()))),
            None => {
                self.failure_returned = true;
                Err(Error::SessionExpired)
            }
        }
    }

    fn has_pending_session_failure(&self) -> bool {
        self.failed.load(Ordering::Acquire) && !self.failure_returned
    }

    fn is_connected(&self) -> bool {
        true
    }

    async fn close(&mut self) -> Result<()> {
        Ok(())
    }

    fn supports_session_recovery(&self) -> bool {
        self.recovery
    }
}

const ANSWER: &str = r#"{"jsonrpc":"2.0","id":REQUEST_ID,"result":{"answered":true}}"#;

/// The session fails while the loop waits, at the moment a server request's
/// outcome becomes ready. The loop's guard was sampled before the wait, so
/// the outcome's reply used to go out, fail, and end the loop with the
/// client's answered request still queued. Which branch wins is random, so
/// repeat it.
#[tokio::test]
async fn a_server_request_outcome_ready_as_the_session_fails_waits_for_the_backlog() {
    /// Fails the session from inside the server request's handler, which
    /// runs on its own task while the loop waits.
    struct FailsSession(Arc<AtomicBool>);

    #[async_trait]
    impl ClientHandler for FailsSession {
        async fn handle_list_roots(
            &self,
        ) -> std::result::Result<ListRootsResult, tower_mcp_types::JsonRpcError> {
            self.0.store(true, Ordering::Release);
            Ok(ListRootsResult {
                roots: vec![],
                meta: None,
            })
        }
    }

    for round in 0..100 {
        let failed = Arc::new(AtomicBool::new(false));
        let transport = FailedSessionTransport {
            failed: failed.clone(),
            fail_on_request: false,
            before_failure: [r#"{"jsonrpc":"2.0","id":99,"method":"roots/list"}"#.to_string()]
                .into(),
            backlog: [ANSWER.to_string()].into(),
            send_after_failure: SendAfterFailure::Error,
            request_id: None,
            failure_returned: false,
            recovery: false,
            sent_after_failure: Default::default(),
        };
        let client = McpClient::connect_with_handler(transport, FailsSession(failed))
            .await
            .unwrap();

        let answer = tokio::time::timeout(
            Duration::from_secs(5),
            client.request::<_, serde_json::Value>("first", &serde_json::json!({})),
        )
        .await
        .expect("the request settles")
        .unwrap_or_else(|error| panic!("round {round}: {error:?}"));
        assert_eq!(
            answer,
            serde_json::json!({"answered": true}),
            "round {round}"
        );
    }
}

/// An invalid server request in the backlog is refused with an error
/// response. Sent inline during the drain, that response held the rest of
/// the backlog behind a send that can wait.
#[tokio::test]
async fn an_invalid_request_in_the_backlog_is_not_answered_during_the_drain() {
    let transport = FailedSessionTransport {
        failed: Arc::new(AtomicBool::new(false)),
        fail_on_request: true,
        before_failure: Default::default(),
        backlog: [
            r#"{"jsonrpc":"2.0","id":true,"method":"ping"}"#.to_string(),
            ANSWER.to_string(),
        ]
        .into(),
        send_after_failure: SendAfterFailure::Hang,
        request_id: None,
        failure_returned: false,
        recovery: false,
        sent_after_failure: Default::default(),
    };
    let client = McpClient::connect(transport).await.unwrap();

    let answer = tokio::time::timeout(
        Duration::from_secs(5),
        client.request::<_, serde_json::Value>("first", &serde_json::json!({})),
    )
    .await
    .expect("the answer queued behind the invalid request is delivered")
    .unwrap();
    assert_eq!(answer, serde_json::json!({"answered": true}));
}

/// On a session that can recover, a reset queued behind the failure clears
/// the expiry that kept a deferred outcome's reply off the wire. The reply
/// answers a request from the session that ended, so the reset discards it.
/// The reset and the deferred outcome are both ready after the drain and
/// the loop picks one at random, so repeat it.
#[tokio::test]
async fn a_reset_discards_an_outcome_deferred_for_the_old_session() {
    type ResetSlot = Arc<Mutex<Option<mpsc::Sender<LoopCommand>>>>;
    type ResetDone = Arc<Mutex<Option<oneshot::Receiver<()>>>>;

    /// Fails the session and queues a reset from inside the server
    /// request's handler, so both are in place when its outcome is ready.
    struct FailsAndResets {
        failed: Arc<AtomicBool>,
        commands: ResetSlot,
        done: ResetDone,
    }

    #[async_trait]
    impl ClientHandler for FailsAndResets {
        async fn handle_list_roots(
            &self,
        ) -> std::result::Result<ListRootsResult, tower_mcp_types::JsonRpcError> {
            self.failed.store(true, Ordering::Release);
            let (done_tx, done_rx) = oneshot::channel();
            let commands = self.commands.lock().unwrap().clone().unwrap();
            commands
                .try_send(LoopCommand::ResetSession {
                    end_on_server: false,
                    done_tx,
                })
                .ok()
                .unwrap();
            *self.done.lock().unwrap() = Some(done_rx);
            Ok(ListRootsResult {
                roots: vec![],
                meta: None,
            })
        }
    }

    for round in 0..100 {
        let failed = Arc::new(AtomicBool::new(false));
        let sent_after_failure = Arc::new(Mutex::new(Vec::new()));
        let commands = ResetSlot::default();
        let done = ResetDone::default();
        let transport = FailedSessionTransport {
            failed: failed.clone(),
            fail_on_request: false,
            before_failure: [r#"{"jsonrpc":"2.0","id":99,"method":"roots/list"}"#.to_string()]
                .into(),
            backlog: [ANSWER.to_string()].into(),
            send_after_failure: SendAfterFailure::Record,
            request_id: None,
            failure_returned: false,
            recovery: true,
            sent_after_failure: sent_after_failure.clone(),
        };
        let handler = FailsAndResets {
            failed,
            commands: commands.clone(),
            done: done.clone(),
        };
        let client = McpClient::connect_with_handler(transport, handler)
            .await
            .unwrap();
        *commands.lock().unwrap() = Some(client.session.command_tx.clone());

        let answer = tokio::time::timeout(
            Duration::from_secs(5),
            client.request::<_, serde_json::Value>("first", &serde_json::json!({})),
        )
        .await
        .expect("the request settles")
        .unwrap_or_else(|error| panic!("round {round}: {error:?}"));
        assert_eq!(
            answer,
            serde_json::json!({"answered": true}),
            "round {round}"
        );

        let reset_done = done.lock().unwrap().take().unwrap();
        tokio::time::timeout(Duration::from_secs(5), reset_done)
            .await
            .expect("the reset runs")
            .unwrap();
        // Let the loop take whatever it still holds for the old session.
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        let sent = sent_after_failure.lock().unwrap();
        assert!(
            sent.iter().all(|frame| frame["id"] != 99),
            "round {round}: the old session's reply was sent: {sent:?}"
        );
    }
}
