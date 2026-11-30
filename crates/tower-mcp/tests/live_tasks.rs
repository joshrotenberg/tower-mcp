//! Live task execution (#1246).
//!
//! The distinguishing property is that the handler future stays alive across
//! an input round trip. A replayed handler is invoked again from the top,
//! which for a handler owning a subprocess or an open stream starts a second
//! operation instead of continuing the first. These tests assert the handler
//! runs exactly once no matter how many rounds of input it asks for.

#![cfg(feature = "stateless")]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde::Deserialize;
use serde_json::json;
use tower_mcp::async_task::{MemoryTaskStore, MemoryTaskStoreConfig, TaskPresence, TaskStore};
use tower_mcp::client::{ChannelTransport, McpClient};
use tower_mcp::protocol::{
    ElicitAction, ElicitFormParams, ElicitFormSchema, ElicitRequestParams, ElicitResult,
    InputRequest, InputRequests, InputRequiredResult, InputResponse, RequestOutcome, TaskStatus,
};
use tower_mcp::schemars::JsonSchema;
use tower_mcp::{
    CallToolResult, Error, JsonRpcError, McpRouter, PanicPolicy, ProtocolSupport, RequestContext,
    TaskContext, TaskErrorPolicy, TaskFailure, TaskOperation, TaskOutcome, Tool, ToolBuilder,
};

#[derive(Debug, Deserialize, JsonSchema)]
struct NoArgs {}

fn ask(key: &str) -> InputRequests {
    let mut requests: InputRequests = Default::default();
    requests.insert(
        key.to_string(),
        InputRequest::Elicit(ElicitRequestParams::Form(ElicitFormParams {
            mode: None,
            message: format!("answer {key}?"),
            requested_schema: ElicitFormSchema::new(),
            meta: None,
        })),
    );
    requests
}

/// Wait for a task to reach a status, or panic with what it actually reached.
async fn await_status(store: &MemoryTaskStore, id: &str, want: TaskStatus) {
    for _ in 0..100 {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        let task = store.get_task(id).await.unwrap().unwrap();
        if task.status == want {
            return;
        }
    }
    let (task, result, error) = store.get_task_result(id).await.unwrap().unwrap();
    panic!(
        "wanted {want:?}, task sat at {:?} msg={:?} result={:?} error={:?}",
        task.status, task.status_message, result, error
    );
}

async fn answer(client: &McpClient, task_id: &str, key: &str) {
    client
        .task_update(
            task_id,
            [(
                key.to_string(),
                InputResponse::Elicit(ElicitResult {
                    action: ElicitAction::Accept,
                    content: None,
                    meta: None,
                }),
            )]
            .into_iter()
            .collect(),
        )
        .await
        .expect("update accepted");
}

/// The acceptance criterion from #1246: one invocation across several rounds.
#[tokio::test]
async fn a_live_handler_runs_once_across_multiple_input_rounds() {
    let invocations = Arc::new(AtomicUsize::new(0));
    let counter = invocations.clone();

    let tool = ToolBuilder::new("live")
        .description("Asks twice, runs once")
        .live_task_handler(move |task: TaskContext, _input: NoArgs| {
            let counter = counter.clone();
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                // State local to this future. A replayed handler would lose it.
                let mut seen = Vec::new();
                let first = task.require_input(ask("one")).await?;
                seen.extend(first.into_keys());
                let second = task.require_input(ask("two")).await?;
                seen.extend(second.into_keys());
                seen.sort();
                Ok(TaskOutcome::Completed(CallToolResult::text(seen.join(","))))
            }
        })
        .build();

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("live", "1.0.0")
        .task_store(store.clone())
        .tool(tool)
        .with_tasks();

    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    let task_id = client
        .call_tool_as_task("live", json!({}), None)
        .await
        .expect("task created")
        .task
        .task_id;

    await_status(&store, &task_id, TaskStatus::InputRequired).await;
    assert_eq!(
        invocations.load(Ordering::SeqCst),
        1,
        "the handler starts once"
    );
    answer(&client, &task_id, "one").await;

    await_status(&store, &task_id, TaskStatus::InputRequired).await;
    answer(&client, &task_id, "two").await;

    await_status(&store, &task_id, TaskStatus::Completed).await;
    assert_eq!(
        invocations.load(Ordering::SeqCst),
        1,
        "and is never invoked again, however many rounds it asks for"
    );

    let (_, result, _) = store.get_task_result(&task_id).await.unwrap().unwrap();
    assert_eq!(
        result.unwrap().all_text(),
        "one,two",
        "state accumulated across both rounds survived, which replay could not do"
    );
}

/// A live task records no invocation arguments, which is how a server keeps
/// prompts or credentials out of durable storage.
#[tokio::test]
async fn a_live_task_persists_no_arguments() {
    let tool = ToolBuilder::new("live")
        .description("Completes immediately")
        .live_task_handler(|_task: TaskContext, _input: serde_json::Value| async move {
            Ok(TaskOutcome::Completed(CallToolResult::text("ok")))
        })
        .build();

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("live", "1.0.0")
        .task_store(store.clone())
        .tool(tool)
        .with_tasks();

    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    let task_id = client
        .call_tool_as_task("live", json!({"secret": "hunter2"}), None)
        .await
        .expect("task created")
        .task
        .task_id;
    await_status(&store, &task_id, TaskStatus::Completed).await;

    let resume = store.resume_context(&task_id).await.unwrap().unwrap();
    assert_eq!(
        resume.arguments,
        serde_json::Value::Null,
        "the secret must never have been written to the store"
    );
}

/// Cancellation is signalled, not imposed. The task stays non-terminal until
/// the handler says it finished unwinding.
#[tokio::test]
async fn cancellation_is_confirmed_by_the_handler_rather_than_imposed() {
    let tore_down = Arc::new(AtomicUsize::new(0));
    let counter = tore_down.clone();

    let tool = ToolBuilder::new("live")
        .description("Waits, then unwinds on cancel")
        .live_task_handler(move |task: TaskContext, _input: NoArgs| {
            let counter = counter.clone();
            async move {
                // Propagating with `?` is the ordinary way to unwind.
                let result = task.require_input(ask("never")).await;
                counter.fetch_add(1, Ordering::SeqCst);
                result?;
                Ok(TaskOutcome::Completed(CallToolResult::text("unreachable")))
            }
        })
        .build();

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("live", "1.0.0")
        .task_store(store.clone())
        .tool(tool)
        .with_tasks();

    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    let task_id = client
        .call_tool_as_task("live", json!({}), None)
        .await
        .expect("task created")
        .task
        .task_id;
    await_status(&store, &task_id, TaskStatus::InputRequired).await;

    client
        .task_cancel(&task_id, Some("client stopped".to_string()))
        .await
        .expect("cancel accepted");

    await_status(&store, &task_id, TaskStatus::Cancelled).await;
    assert_eq!(
        tore_down.load(Ordering::SeqCst),
        1,
        "the handler ran its teardown rather than being abandoned"
    );
    let task = store.get_task(&task_id).await.unwrap().unwrap();
    assert_eq!(
        task.status_message.as_deref(),
        Some("Cancelled: client stopped"),
        "a live cancellation must preserve the client's reason"
    );
}

// ============================================================================
// Host lifecycle control (#1398)
// ============================================================================

/// The public handle reports ID-bearing executions and does not finish its
/// drain until the handler has settled and its terminal state is durable.
#[tokio::test]
async fn live_execution_handle_reports_ids_and_drains_after_terminal_write() {
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let handler_started = started.clone();
    let handler_release = release.clone();
    let tool = ToolBuilder::new("live")
        .description("Waits for the test to release it")
        .live_task_handler(move |_task: TaskContext, _input: NoArgs| {
            let started = handler_started.clone();
            let release = handler_release.clone();
            async move {
                started.notify_one();
                release.notified().await;
                Ok(TaskOutcome::Completed(CallToolResult::text("done")))
            }
        })
        .build();

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("live", "1.0.0")
        .task_store(store.clone())
        .tool(tool)
        .with_tasks();
    let executions = router.live_task_execution_handle();
    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    let task_id = client
        .call_tool_as_task("live", json!({}), None)
        .await
        .expect("task created")
        .task
        .task_id;
    started.notified().await;

    assert_eq!(executions.active_count(), 1);
    assert_eq!(executions.active_task_ids(), vec![task_id.clone()]);

    let drain_handle = executions.clone();
    let mut drain = tokio::spawn(async move { drain_handle.drained().await });
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(30), &mut drain)
            .await
            .is_err(),
        "drain must remain pending while the handler owns its execution"
    );

    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(5), drain)
        .await
        .expect("drain timed out")
        .expect("drain task panicked");

    assert_eq!(executions.active_count(), 0);
    assert!(executions.active_task_ids().is_empty());
    let task = store.get_task(&task_id).await.unwrap().unwrap();
    assert_eq!(
        task.status,
        TaskStatus::Completed,
        "terminal state must be durable before drained resolves"
    );
}

/// Host cancellation reaches the handler, permits observable cleanup, and
/// supplies the reason used when the handler returns no more-specific one.
#[tokio::test]
async fn host_cancel_all_propagates_reason_and_waits_for_cleanup() {
    let started = Arc::new(tokio::sync::Notify::new());
    let handler_started = started.clone();
    let cleaned_up = Arc::new(AtomicUsize::new(0));
    let handler_cleaned_up = cleaned_up.clone();
    let tool = ToolBuilder::new("live")
        .description("Cleans up after host cancellation")
        .live_task_handler(move |task: TaskContext, _input: NoArgs| {
            let started = handler_started.clone();
            let cleaned_up = handler_cleaned_up.clone();
            async move {
                started.notify_one();
                task.cancelled().await;
                assert_eq!(
                    task.cancellation_reason().as_deref(),
                    Some("deployment shutdown")
                );
                cleaned_up.fetch_add(1, Ordering::SeqCst);
                Ok(TaskOutcome::Cancelled { message: None })
            }
        })
        .build();

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("live", "1.0.0")
        .task_store(store.clone())
        .tool(tool)
        .with_tasks();
    let executions = router.live_task_execution_handle();
    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");
    let task_id = client
        .call_tool_as_task("live", json!({}), None)
        .await
        .expect("task created")
        .task
        .task_id;
    started.notified().await;

    executions.close_admission();
    assert_eq!(executions.cancel_all("deployment shutdown"), 1);
    tokio::time::timeout(std::time::Duration::from_secs(5), executions.drained())
        .await
        .expect("live execution did not drain");

    assert_eq!(cleaned_up.load(Ordering::SeqCst), 1);
    let task = store.get_task(&task_id).await.unwrap().unwrap();
    assert_eq!(task.status, TaskStatus::Cancelled);
    assert_eq!(
        task.status_message.as_deref(),
        Some("Cancelled: deployment shutdown")
    );
}

/// Preparation is inside the lifecycle boundary even though no ID has yet
/// been published. Cancellation cannot be lost when that reservation promotes
/// to a registered task immediately before spawning the handler.
#[tokio::test]
async fn close_cancel_and_drain_cover_a_blocked_task_preparation() {
    let preparing = Arc::new(tokio::sync::Notify::new());
    let prepare_started = preparing.clone();
    let preparation_cleaned_up = Arc::new(AtomicUsize::new(0));
    let prepare_cleaned_up = preparation_cleaned_up.clone();
    let tool = ToolBuilder::new("live")
        .description("Blocks in preparation")
        .live_task_handler(|task: TaskContext, _input: NoArgs| async move {
            // A cancellation raised against the anonymous reservation must be
            // present as soon as the ID-bearing handler begins.
            task.require_input(ask("never")).await?;
            Ok(TaskOutcome::Completed(CallToolResult::text("unreachable")))
        })
        .build()
        .with_task_preparation(move |task: TaskContext, _args: serde_json::Value| {
            let started = prepare_started.clone();
            let cleaned_up = prepare_cleaned_up.clone();
            async move {
                started.notify_one();
                // Host cancellation must reach the anonymous reservation, not
                // wait until preparation happens to finish on its own.
                task.cancelled().await;
                assert_eq!(
                    task.cancellation_reason().as_deref(),
                    Some("shutdown during preparation")
                );
                cleaned_up.fetch_add(1, Ordering::SeqCst);
                Ok(tower_mcp::TaskPreparation::new())
            }
        });

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("live", "1.0.0")
        .task_store(store.clone())
        .tool(tool)
        .with_tasks();
    let executions = router.live_task_execution_handle();
    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    let call = tokio::spawn(async move { client.call_tool_as_task("live", json!({}), None).await });
    preparing.notified().await;
    assert_eq!(executions.active_count(), 1);
    assert!(
        executions.active_task_ids().is_empty(),
        "a preparation reservation has no public task ID yet"
    );

    let drain_handle = executions.clone();
    let mut drain = tokio::spawn(async move { drain_handle.drained().await });
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(30), &mut drain)
            .await
            .is_err(),
        "a blocked preparation reservation must hold the drain open"
    );

    executions.close_admission();
    assert_eq!(executions.cancel_all("shutdown during preparation"), 1);
    let task_id = call
        .await
        .expect("call task panicked")
        .expect("task created")
        .task
        .task_id;
    tokio::time::timeout(std::time::Duration::from_secs(5), drain)
        .await
        .expect("drain timed out")
        .expect("drain task panicked");

    assert_eq!(preparation_cleaned_up.load(Ordering::SeqCst), 1);
    let task = store.get_task(&task_id).await.unwrap().unwrap();
    assert_eq!(task.status, TaskStatus::Cancelled);
    assert_eq!(
        task.status_message.as_deref(),
        Some("Cancelled: shutdown during preparation")
    );
}

/// Closing admission fails before task allocation and does not affect any
/// other router operation.
#[tokio::test]
async fn closed_live_admission_rejects_without_creating_a_task() {
    let handler_calls = Arc::new(AtomicUsize::new(0));
    let calls = handler_calls.clone();
    let tool = ToolBuilder::new("live")
        .description("Must never start")
        .live_task_handler(move |_task: TaskContext, _input: NoArgs| {
            let calls = calls.clone();
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(TaskOutcome::Completed(CallToolResult::text("unexpected")))
            }
        })
        .build();

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("live", "1.0.0")
        .task_store(store.clone())
        .tool(tool)
        .with_tasks();
    let executions = router.live_task_execution_handle();
    executions.close_admission();

    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");
    let error = client
        .call_tool_as_task("live", json!({}), None)
        .await
        .expect_err("closed admission must reject the call");
    assert!(
        error.to_string().contains("admission is closed"),
        "rejection should be a clean protocol error: {error}"
    );
    assert_eq!(handler_calls.load(Ordering::SeqCst), 0);
    assert!(store.list_tasks(None).await.unwrap().is_empty());
    assert_eq!(executions.active_count(), 0);
    tokio::time::timeout(std::time::Duration::from_secs(1), executions.drained())
        .await
        .expect("an empty registry drains immediately");
}

/// The host handle is deliberately not a proxy for all TaskStore activity.
/// Closing it must leave the replay-based task executor unchanged.
#[tokio::test]
async fn closed_live_admission_does_not_reject_replay_tasks() {
    let tool = ToolBuilder::new("replay")
        .description("Uses the replay task path")
        .task_support(tower_mcp::TaskSupportMode::Required)
        .handler(|_input: NoArgs| async move { Ok(CallToolResult::text("done")) })
        .build();
    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("replay", "1.0.0")
        .task_store(store.clone())
        .tool(tool)
        .with_tasks();
    let executions = router.live_task_execution_handle();
    executions.close_admission();

    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");
    let task_id = client
        .call_tool_as_task("replay", json!({}), None)
        .await
        .expect("replay task remains admitted")
        .task
        .task_id;
    await_status(&store, &task_id, TaskStatus::Completed).await;
    assert_eq!(executions.active_count(), 0);
    assert!(executions.active_task_ids().is_empty());
}

// ============================================================================
// Clone, prefix, and nest (#1295)
// ============================================================================

/// #1295: `Tool::clone` and `Tool::with_name_prefix` set `live_handler: None`,
/// so a cloned or prefixed live tool still advertised
/// `TaskSupportMode::Required` while having neither a live handler nor an
/// ordinary service. Ordinary router lookup clones `Arc<Tool>` and stayed
/// correct, which is why nothing caught it.
///
/// This asserts the nested tool actually runs a task to completion. Checking
/// that the field survived would pass even if the clone were otherwise broken.
#[tokio::test]
async fn a_nested_live_tool_still_runs() {
    let tool = ToolBuilder::new("run")
        .description("Completes immediately")
        .live_task_handler(|_task: TaskContext, _input: NoArgs| async move {
            Ok(TaskOutcome::Completed(CallToolResult::text("ran")))
        })
        .build();

    let inner = McpRouter::new().server_info("inner", "1.0.0").tool(tool);

    let store = Arc::new(MemoryTaskStore::new());
    let outer = McpRouter::new()
        .server_info("outer", "1.0.0")
        .task_store(store.clone())
        .nest("provider", inner)
        .with_tasks();

    let client = McpClient::connect(ChannelTransport::new(outer))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    let names: Vec<String> = client
        .list_tools()
        .await
        .expect("list")
        .tools
        .into_iter()
        .map(|t| t.name)
        .collect();
    assert!(
        names.iter().any(|n| n == "provider.run"),
        "nested tool must be listed: {names:?}"
    );

    let task_id = client
        .call_tool_as_task("provider.run", json!({}), None)
        .await
        .expect("task created")
        .task
        .task_id;
    await_status(&store, &task_id, TaskStatus::Completed).await;

    let (_, result, _) = store.get_task_result(&task_id).await.unwrap().unwrap();
    assert_eq!(
        result.unwrap().all_text(),
        "ran",
        "the nested live handler must actually execute"
    );
}

/// A guard on a live tool must reject through the ordinary domain-error path
/// rather than panicking on the absent service.
#[tokio::test]
async fn a_guard_on_a_live_tool_rejects_without_panicking() {
    let tool = ToolBuilder::new("guarded")
        .description("Always rejected")
        .live_task_handler(|_task: TaskContext, _input: NoArgs| async move {
            Ok(TaskOutcome::Completed(CallToolResult::text(
                "should not run",
            )))
        })
        .build()
        .with_guard(|_req: &tower_mcp::ToolRequest| Err("nope".to_string()));

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("guarded", "1.0.0")
        .task_store(store.clone())
        .tool(tool)
        .with_tasks();

    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    let task_id = client
        .call_tool_as_task("guarded", json!({}), None)
        .await
        .expect("task created")
        .task
        .task_id;
    await_status(&store, &task_id, TaskStatus::Completed).await;

    let (_, result, _) = store.get_task_result(&task_id).await.unwrap().unwrap();
    let result = result.expect("a rejected call still produces a result");
    assert!(result.is_error, "the guard rejection is a domain error");
    assert!(result.all_text().contains("nope"));
}

// ============================================================================
// Cancellation ordering (#1294)
// ============================================================================

/// #1294, startup window: the spawned future inspected the store token before
/// registering its live handle, so a `tasks/cancel` in between found no handle,
/// took the store path, terminalized, and acknowledged, after which the handler
/// ran on against an already-cancelled task.
///
/// This asserts the invariant, not the race. The two statements have no `await`
/// between them, so the window only exists across threads and this test passes
/// against the old ordering as well; it was checked. What it does guard is that
/// a cancel arriving before the handler starts is still observed at all, which
/// is the property the reordering must not break.
#[tokio::test]
async fn cancelling_before_the_handler_starts_is_still_observed() {
    let started = Arc::new(AtomicUsize::new(0));
    let finished = Arc::new(AtomicUsize::new(0));
    let (s, f) = (started.clone(), finished.clone());

    let tool = ToolBuilder::new("live")
        .description("Waits forever unless cancelled")
        .live_task_handler(move |task: TaskContext, _input: NoArgs| {
            let (s, f) = (s.clone(), f.clone());
            async move {
                s.fetch_add(1, Ordering::SeqCst);
                // Never answered, so only cancellation ends this.
                let result = task.require_input(ask("never")).await;
                f.fetch_add(1, Ordering::SeqCst);
                result?;
                Ok(TaskOutcome::Completed(CallToolResult::text("unreachable")))
            }
        })
        .build();

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("live", "1.0.0")
        .task_store(store.clone())
        .tool(tool)
        .with_tasks();

    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    let task_id = client
        .call_tool_as_task("live", json!({}), None)
        .await
        .expect("task created")
        .task
        .task_id;

    // No sleep: cancel as soon as the handle exists.
    client.task_cancel(&task_id, None).await.expect("cancel");

    await_status(&store, &task_id, TaskStatus::Cancelled).await;
    assert_eq!(
        started.load(Ordering::SeqCst),
        finished.load(Ordering::SeqCst),
        "a handler that started must also have unwound; the previous ordering \
         left it running against a cancelled task"
    );
}

/// #1294, completion window: the handle was unregistered before the outcome was
/// persisted, so a cancel in that interval took the store path and could write
/// `cancelled` over a task whose handler had already produced a result.
///
/// A completion is allowed to win the race, which is the documented semantic.
#[tokio::test]
async fn a_completion_is_not_overwritten_by_a_late_cancellation() {
    let tool = ToolBuilder::new("live")
        .description("Completes immediately")
        .live_task_handler(|_task: TaskContext, _input: NoArgs| async move {
            Ok(TaskOutcome::Completed(CallToolResult::text("done")))
        })
        .build();

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("live", "1.0.0")
        .task_store(store.clone())
        .tool(tool)
        .with_tasks();

    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    // Repeated because the interesting interleaving is timing-dependent. This
    // does not reliably reproduce the old bug either; it asserts that whichever
    // writer wins, the recorded status and the recorded result agree.
    for round in 0..25 {
        let task_id = client
            .call_tool_as_task("live", json!({}), None)
            .await
            .expect("task created")
            .task
            .task_id;
        let _ = client.task_cancel(&task_id, None).await;

        for _ in 0..100 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            let task = store.get_task(&task_id).await.unwrap().unwrap();
            if task.status.is_terminal() {
                let (_, result, _) = store.get_task_result(&task_id).await.unwrap().unwrap();
                // Whichever wins, the two must agree: a task recorded as
                // completed must carry the handler's result, and a cancelled
                // one must not claim a result it never produced.
                match task.status {
                    TaskStatus::Completed => assert_eq!(
                        result.expect("completed carries its result").all_text(),
                        "done",
                        "round {round}"
                    ),
                    TaskStatus::Cancelled => {}
                    other => panic!("round {round}: unexpected terminal {other:?}"),
                }
                break;
            }
        }
    }
}

// ============================================================================
// Panic isolation (#1305)
// ============================================================================

fn panicking_live_router(catch: bool) -> (Arc<MemoryTaskStore>, McpRouter) {
    let boom = ToolBuilder::new("boom")
        .description("Panics")
        .live_task_handler(|_task: TaskContext, _input: NoArgs| async move {
            panic!("live handler exploded");
            #[allow(unreachable_code)]
            Ok(TaskOutcome::Completed(CallToolResult::text("unreachable")))
        })
        .build();
    let fine = ToolBuilder::new("fine")
        .description("Works")
        .live_task_handler(|_task: TaskContext, _input: NoArgs| async move {
            Ok(TaskOutcome::Completed(CallToolResult::text("ok")))
        })
        .build();

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("panic-live", "1.0.0")
        .task_store(store.clone())
        .tool(boom)
        .tool(fine)
        .with_tasks();
    let router = if catch { router.catch_panics() } else { router };
    (store, router)
}

/// #1305: the live branch had no panic boundary, so a panicking handler
/// unwound before any terminal state was written. The task sat at `working`
/// forever: not failed, not cancelled, and nothing running.
#[tokio::test]
async fn a_panicking_live_handler_reaches_a_terminal_state() {
    let (store, router) = panicking_live_router(true);
    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    let task_id = client
        .call_tool_as_task("boom", json!({}), None)
        .await
        .expect("task created")
        .task
        .task_id;

    await_status(&store, &task_id, TaskStatus::Failed).await;
    let (_, _, error) = store.get_task_result(&task_id).await.unwrap().unwrap();
    let error = error.expect("a failed task carries a structured error");
    assert!(
        error.message.contains("panicked"),
        "the failure must say what happened: {}",
        error.message
    );

    // The decisive part: the server still serves.
    let next = client
        .call_tool_as_task("fine", json!({}), None)
        .await
        .expect("the server must still be serving")
        .task
        .task_id;
    await_status(&store, &next, TaskStatus::Completed).await;
}

/// #1306: live execution uses the same root-router disclosure policy as
/// ordinary and replayed handlers while retaining its `failed` Task outcome.
#[tokio::test]
async fn a_panicking_live_handler_uses_the_redacted_policy() {
    const TOOL_NAME: &str = "private.provider.live";
    const PAYLOAD: &str = "secret live provider payload";
    const SAFE_MESSAGE: &str = "internal tool failure";

    let boom = ToolBuilder::new(TOOL_NAME)
        .description("Panics")
        .live_task_handler(|_task: TaskContext, _input: NoArgs| async move {
            panic!("{PAYLOAD}");
            #[allow(unreachable_code)]
            Ok(TaskOutcome::Completed(CallToolResult::text("unreachable")))
        })
        .build();
    let fine = ToolBuilder::new("fine")
        .description("Works")
        .live_task_handler(|_task: TaskContext, _input: NoArgs| async move {
            Ok(TaskOutcome::Completed(CallToolResult::text("ok")))
        })
        .build();
    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("panic-live", "1.0.0")
        .task_store(store.clone())
        .tool(boom)
        .tool(fine)
        .with_tasks()
        .catch_panics_with(PanicPolicy::redacted(SAFE_MESSAGE));
    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    let task_id = client
        .call_tool_as_task(TOOL_NAME, json!({}), None)
        .await
        .expect("task created")
        .task
        .task_id;
    await_status(&store, &task_id, TaskStatus::Failed).await;

    let (_, _, error) = store.get_task_result(&task_id).await.unwrap().unwrap();
    let error = error.expect("a failed task carries a structured error");
    assert_eq!(error.message, SAFE_MESSAGE);
    assert!(!error.message.contains(TOOL_NAME));
    assert!(!error.message.contains(PAYLOAD));

    let next = client
        .call_tool_as_task("fine", json!({}), None)
        .await
        .expect("the server must still be serving")
        .task
        .task_id;
    await_status(&store, &next, TaskStatus::Completed).await;
}

/// Unclassified handler errors can contain provider details in their Display
/// text. They reach the Task policy by kind, without exposing that text.
#[tokio::test]
async fn a_live_handler_error_flows_through_the_task_policy() {
    const SECRET: &str = "provider stderr: token=private";
    let broken = ToolBuilder::new("broken")
        .description("Returns an unclassified error")
        .live_task_handler(|_task: TaskContext, _input: NoArgs| async move {
            Err::<TaskOutcome, _>(Error::tool(SECRET))
        })
        .build();
    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .task_store(store.clone())
        .tool(broken)
        .with_tasks()
        .task_error_policy(TaskErrorPolicy::new(|context| {
            assert_eq!(context.operation(), TaskOperation::Execute);
            assert!(matches!(context.failure(), TaskFailure::Handler));
            JsonRpcError::internal_error("mapped handler failure")
                .with_data(json!({"kind": "internal", "phase": "provider_execution"}))
        }));
    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    let task_id = client
        .call_tool_as_task("broken", json!({}), None)
        .await
        .expect("task created")
        .task
        .task_id;
    await_status(&store, &task_id, TaskStatus::Failed).await;
    let (_, _, error) = store.get_task_result(&task_id).await.unwrap().unwrap();
    let error = error.expect("a failed task carries a structured error");
    assert_eq!(error.message, "mapped handler failure");
    assert!(!format!("{error:?}").contains(SECRET));
    assert_eq!(error.data.as_ref().unwrap()["phase"], "provider_execution");
}

/// The registry entry must be released however the handler leaves, so a later
/// cancellation does not target a dead handle. This holds without
/// `catch_panics` too: opting out means the bug stays visible, not that
/// registry state leaks.
#[tokio::test]
async fn a_panicking_live_handler_releases_its_registry_entry() {
    for catch in [true, false] {
        let (store, router) = panicking_live_router(catch);
        let client = McpClient::connect(ChannelTransport::new(router))
            .await
            .expect("connect");
        client.initialize("t", "1.0.0").await.expect("init");

        let task_id = client
            .call_tool_as_task("boom", json!({}), None)
            .await
            .expect("task created")
            .task
            .task_id;

        // Let the handler panic and unwind.
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;

        // With a stale entry the router takes the live path, signals a handle
        // nobody reads, and leaves the task non-terminal. With the entry gone
        // it takes the store path and terminalizes.
        let cancellation = client.task_cancel(&task_id, None).await;
        if catch {
            assert!(
                cancellation.is_err(),
                "a caught panic is already Failed; a successful legacy cancel would mean a stale live registration handled it"
            );
        } else {
            cancellation.expect("an uncaught panic leaves a working task for store cancellation");
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;

        let task = store.get_task(&task_id).await.unwrap().unwrap();
        assert!(
            task.status.is_terminal(),
            "catch_panics={catch}: cancelling after a panic must terminalize, \
             which a stale registry entry would prevent (status {:?})",
            task.status
        );
    }
}

// ============================================================================
// Request context in live handlers (#1301)
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
struct Principal(String);

/// #1301: the internal trait carried the `RequestContext` from #1298, but the
/// public closure adapter discarded it, so a live handler could not read an
/// authenticated principal, a trace id, or anything task preparation added
/// without keeping its own registry keyed by task id.
#[tokio::test]
async fn a_contextual_live_handler_sees_a_preparation_extension() {
    let tool = ToolBuilder::new("whoami")
        .description("Reports the prepared principal")
        .live_task_handler_with_context(
            |ctx: RequestContext, _task: TaskContext, _input: NoArgs| async move {
                let who = ctx
                    .extension::<Principal>()
                    .map(|p| p.0.clone())
                    .unwrap_or_else(|| "absent".to_string());
                Ok(TaskOutcome::Completed(CallToolResult::text(who)))
            },
        )
        .build()
        .with_task_preparation(|_task: TaskContext, _args: serde_json::Value| async move {
            Ok(tower_mcp::TaskPreparation::new()
                .with_extension(Principal("prepared-caller".to_string())))
        });

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("ctx", "1.0.0")
        .task_store(store.clone())
        .tool(tool)
        .with_tasks();

    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    let task_id = client
        .call_tool_as_task("whoami", json!({}), None)
        .await
        .expect("task created")
        .task
        .task_id;
    await_status(&store, &task_id, TaskStatus::Completed).await;

    let (_, result, _) = store.get_task_result(&task_id).await.unwrap().unwrap();
    assert_eq!(
        result.unwrap().all_text(),
        "prepared-caller",
        "the preparation extension must reach the live handler"
    );
}

/// #1295 was exactly this bug class for the simple form, so the contextual
/// form is checked on the same transformation paths rather than assumed to
/// inherit the fix.
#[tokio::test]
async fn a_contextual_live_handler_survives_nest_and_guard() {
    let tool = ToolBuilder::new("run")
        .description("Contextual")
        .live_task_handler_with_context(
            |_ctx: RequestContext, _task: TaskContext, _input: NoArgs| async move {
                Ok(TaskOutcome::Completed(CallToolResult::text("ran")))
            },
        )
        .build()
        // A guard that admits everything still replaces the handler, so this
        // exercises the guarded wrapper surviving the prefix as well.
        .with_guard(|_req: &tower_mcp::ToolRequest| Ok(()));

    let inner = McpRouter::new().server_info("inner", "1.0.0").tool(tool);
    let store = Arc::new(MemoryTaskStore::new());
    let outer = McpRouter::new()
        .server_info("outer", "1.0.0")
        .task_store(store.clone())
        .nest("provider", inner)
        .with_tasks();

    let client = McpClient::connect(ChannelTransport::new(outer))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    let task_id = client
        .call_tool_as_task("provider.run", json!({}), None)
        .await
        .expect("task created")
        .task
        .task_id;
    await_status(&store, &task_id, TaskStatus::Completed).await;

    let (_, result, _) = store.get_task_result(&task_id).await.unwrap().unwrap();
    assert_eq!(result.unwrap().all_text(), "ran");
}

/// The simple two-argument form stays source-compatible, which the other
/// tests in this file already exercise; this pins it explicitly.
#[tokio::test]
async fn the_simple_live_form_still_compiles_and_runs() {
    let tool = ToolBuilder::new("simple")
        .description("Two-argument form")
        .live_task_handler(|_task: TaskContext, _input: NoArgs| async move {
            Ok(TaskOutcome::Completed(CallToolResult::text("simple")))
        })
        .build();

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("simple", "1.0.0")
        .task_store(store.clone())
        .tool(tool)
        .with_tasks();

    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");
    let task_id = client
        .call_tool_as_task("simple", json!({}), None)
        .await
        .expect("task created")
        .task
        .task_id;
    await_status(&store, &task_id, TaskStatus::Completed).await;
}

// ============================================================================
// Two-phase parking (#1246)
// ============================================================================
//
// `park_input` commits the `input_required` transition and returns without
// suspending, so an execution owner can release admission permits between the
// commit and the wait. That opens a window in which arbitrary code runs, and
// these two tests are the reason the window is safe to open: a response and a
// cancellation are each delivered entirely inside it, and neither is lost.
//
// The handshake is deterministic rather than timed. `Notify::notify_one`
// stores a permit when nobody is waiting, so neither side can miss the other
// no matter which arrives first.

/// An answer that lands after `park_input` and before `wait` must still be
/// delivered. Nothing is waiting on the notification when it fires, so a
/// design that relied on the wakeup alone would hang here forever.
#[tokio::test]
async fn an_answer_that_lands_before_wait_is_not_lost() {
    let parked = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let handler_parked = parked.clone();
    let handler_release = release.clone();

    let tool = ToolBuilder::new("live")
        .description("Parks, stands, then waits")
        .live_task_handler(move |task: TaskContext, _input: NoArgs| {
            let parked = handler_parked.clone();
            let release = handler_release.clone();
            async move {
                let pending = task.park_input(ask("one")).await?;
                // Durably parked, and this handler has not suspended yet.
                // An admission-controlled owner releases its permits here.
                parked.notify_one();
                release.notified().await;

                let answers = pending.wait().await?;
                let keys: Vec<String> = answers.into_keys().collect();
                Ok(TaskOutcome::Completed(CallToolResult::text(keys.join(","))))
            }
        })
        .build();

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("live", "1.0.0")
        .task_store(store.clone())
        .tool(tool)
        .with_tasks();

    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");
    let task_id = client
        .call_tool_as_task("live", json!({}), None)
        .await
        .expect("task created")
        .task
        .task_id;

    // The park has committed, so the question is already visible to a client.
    parked.notified().await;
    await_status(&store, &task_id, TaskStatus::InputRequired).await;

    // Answer while the handler is standing between the two calls.
    answer(&client, &task_id, "one").await;

    release.notify_one();
    await_status(&store, &task_id, TaskStatus::Completed).await;

    let (_, result, _) = store.get_task_result(&task_id).await.unwrap().unwrap();
    let text = serde_json::to_value(result.unwrap()).unwrap()["content"][0]["text"].clone();
    assert_eq!(
        text, "one",
        "the answer arrived while nothing was waiting for it, and must still be delivered"
    );
}

/// The same window, for cancellation. `wait` checks the flag before it awaits
/// anything, so a cancellation raised in the gap ends the task rather than
/// leaving it parked on a question nobody will answer.
#[tokio::test]
async fn a_cancellation_that_lands_before_wait_is_observed() {
    let parked = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let handler_parked = parked.clone();
    let handler_release = release.clone();

    let tool = ToolBuilder::new("live")
        .description("Parks, stands, then waits")
        .live_task_handler(move |task: TaskContext, _input: NoArgs| {
            let parked = handler_parked.clone();
            let release = handler_release.clone();
            async move {
                let pending = task.park_input(ask("never")).await?;
                parked.notify_one();
                release.notified().await;

                // Propagates as TaskCancelled, which the router turns into a
                // cancelled outcome without the handler writing a select!.
                let _answers = pending.wait().await?;
                Ok(TaskOutcome::Completed(CallToolResult::text("unreachable")))
            }
        })
        .build();

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("live", "1.0.0")
        .task_store(store.clone())
        .tool(tool)
        .with_tasks();

    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");
    let task_id = client
        .call_tool_as_task("live", json!({}), None)
        .await
        .expect("task created")
        .task
        .task_id;

    parked.notified().await;
    await_status(&store, &task_id, TaskStatus::InputRequired).await;

    client
        .task_cancel(&task_id, Some("changed my mind".to_string()))
        .await
        .expect("cancel accepted");

    release.notify_one();
    await_status(&store, &task_id, TaskStatus::Cancelled).await;
}

/// #1389: expiry uses the store token that backs the live TaskContext. A task
/// parked on input therefore unwinds at its TTL deadline even though the
/// expired id can no longer be updated or cancelled by a client.
#[tokio::test]
async fn expiry_wakes_a_live_handler_parked_for_input() {
    struct CountDrop(Arc<AtomicUsize>);
    impl Drop for CountDrop {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    let tore_down = Arc::new(AtomicUsize::new(0));
    let handler_tore_down = tore_down.clone();
    let tool = ToolBuilder::new("expiring_live")
        .description("Parks until its server-selected TTL expires")
        .live_task_handler(move |task: TaskContext, _input: NoArgs| {
            let tore_down = handler_tore_down.clone();
            async move {
                let _drop = CountDrop(tore_down);
                task.require_input(ask("never")).await?;
                Ok(TaskOutcome::Completed(CallToolResult::text("unreachable")))
            }
        })
        .build();

    let store = Arc::new(MemoryTaskStore::with_config(
        MemoryTaskStoreConfig::default()
            .default_ttl(std::time::Duration::from_secs(60))
            .cleanup_interval(std::time::Duration::from_secs(60)),
    ));
    let router = McpRouter::new()
        .server_info("live-expiry", "1.0.0")
        .task_store(store.clone())
        .tool(tool)
        .with_tasks();
    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    let task_id = client
        .call_tool_as_task("expiring_live", json!({}), None)
        .await
        .expect("task created")
        .task
        .task_id;
    await_status(&store, &task_id, TaskStatus::InputRequired).await;
    assert!(store.set_ttl(&task_id, 0).await.unwrap());

    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while tore_down.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("expiry did not wake and unwind the input waiter");

    assert!(store.get_task(&task_id).await.unwrap().is_none());
    assert!(matches!(
        store.task_presence(&task_id).await.unwrap(),
        TaskPresence::Expired { .. }
    ));
    assert_eq!(
        tore_down.load(Ordering::SeqCst),
        1,
        "expiry must signal the live execution only once"
    );
}

/// `require_input` is the two calls back to back, so it must keep behaving
/// exactly as it did. This is the same round trip driven through the
/// compatibility wrapper rather than the split.
#[tokio::test]
async fn require_input_still_parks_and_waits_in_one_call() {
    let tool = ToolBuilder::new("live")
        .description("Uses the combined call")
        .live_task_handler(move |task: TaskContext, _input: NoArgs| async move {
            let answers = task.require_input(ask("one")).await?;
            let keys: Vec<String> = answers.into_keys().collect();
            Ok(TaskOutcome::Completed(CallToolResult::text(keys.join(","))))
        })
        .build();

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("live", "1.0.0")
        .task_store(store.clone())
        .tool(tool)
        .with_tasks();

    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");
    let task_id = client
        .call_tool_as_task("live", json!({}), None)
        .await
        .expect("task created")
        .task
        .task_id;

    await_status(&store, &task_id, TaskStatus::InputRequired).await;
    answer(&client, &task_id, "one").await;
    await_status(&store, &task_id, TaskStatus::Completed).await;

    let (_, result, _) = store.get_task_result(&task_id).await.unwrap().unwrap();
    let text = serde_json::to_value(result.unwrap()).unwrap()["content"][0]["text"].clone();
    assert_eq!(text, "one");
}

// ============================================================================
// Live plus fallback (#1246)
// ============================================================================
//
// A `Tool` can now carry a live handler and a synchronous/MRTR fallback at
// the same time: the live handler runs when a call is task-backed, the
// fallback runs when it is not. One tool, one schema, one name -- the router
// already picked between the two by how the call arrived (see `router.rs`);
// what was missing was the ability to build a `Tool` that carries both.

#[derive(Debug, Deserialize, JsonSchema)]
struct MultiInput {
    value: String,
    #[serde(default)]
    ask: bool,
}

/// Bounds an awaited client call so a routing regression that panics a
/// connection task -- rather than returning a clean error -- fails this test
/// instead of hanging the run. Found empirically while mutation-testing
/// `Tool::clone`: dropping the fallback there does not surface as a client
/// error, because the panic happens inside `ChannelTransport`'s background
/// task and the client is left waiting on a response that will never come.
async fn timed<F, T>(fut: F) -> T
where
    F: std::future::Future<Output = T>,
{
    tokio::time::timeout(std::time::Duration::from_secs(5), fut)
        .await
        .expect("call timed out; the connection likely panicked without responding")
}

/// One tool, a live handler and an MRTR fallback, both counted so a test can
/// assert which side actually ran rather than only checking the result text.
fn multi_tool(live_calls: Arc<AtomicUsize>, fallback_calls: Arc<AtomicUsize>) -> Tool {
    ToolBuilder::new("multi")
        .description("Live when Tasks are negotiated, MRTR/synchronous otherwise")
        .live_task_handler(move |_task: TaskContext, input: MultiInput| {
            let live_calls = live_calls.clone();
            async move {
                live_calls.fetch_add(1, Ordering::SeqCst);
                Ok(TaskOutcome::Completed(CallToolResult::text(format!(
                    "live:{}",
                    input.value
                ))))
            }
        })
        .fallback_mrtr_handler(move |ctx: RequestContext, input: MultiInput| {
            let fallback_calls = fallback_calls.clone();
            async move {
                fallback_calls.fetch_add(1, Ordering::SeqCst);
                // A non-empty request_state means this is the client's retry
                // after answering the question below.
                if ctx.request_state().is_some() {
                    return Ok(RequestOutcome::Complete(CallToolResult::text(format!(
                        "resumed:{}",
                        input.value
                    ))));
                }
                if input.ask {
                    return Ok(RequestOutcome::input_required(
                        InputRequiredResult::new().with_request_state("confirm"),
                    ));
                }
                Ok(RequestOutcome::Complete(CallToolResult::text(format!(
                    "sync:{}",
                    input.value
                ))))
            }
        })
        .build()
}

/// A plain, non-task-backed `tools/call` (legacy protocol, no `task` param)
/// must reach the fallback. The live handler has nothing to run for a call
/// that never became a task, so it must not run at all.
#[tokio::test]
async fn a_live_plus_fallback_tool_serves_a_plain_call_through_the_fallback() {
    let live_calls = Arc::new(AtomicUsize::new(0));
    let fallback_calls = Arc::new(AtomicUsize::new(0));
    let tool = multi_tool(live_calls.clone(), fallback_calls.clone());

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("multi", "1.0.0")
        .task_store(store.clone())
        .tool(tool)
        .with_tasks();

    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    let result = timed(client.call_tool("multi", json!({"value": "a"})))
        .await
        .expect("call");
    assert!(!result.is_error);
    assert_eq!(result.all_text(), "sync:a");
    assert_eq!(fallback_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        live_calls.load(Ordering::SeqCst),
        0,
        "the live handler must not run for a plain call"
    );
}

/// The same tool, task-requested, must reach the live handler and never the
/// fallback -- distinguishing this from "any handler ran" is the point.
#[tokio::test]
async fn a_live_plus_fallback_tool_serves_a_task_backed_call_through_the_live_handler() {
    let live_calls = Arc::new(AtomicUsize::new(0));
    let fallback_calls = Arc::new(AtomicUsize::new(0));
    let tool = multi_tool(live_calls.clone(), fallback_calls.clone());

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("multi", "1.0.0")
        .task_store(store.clone())
        .tool(tool)
        .with_tasks();

    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    let task_id = timed(client.call_tool_as_task("multi", json!({"value": "b"}), None))
        .await
        .expect("task created")
        .task
        .task_id;

    await_status(&store, &task_id, TaskStatus::Completed).await;
    let (_, result, _) = store.get_task_result(&task_id).await.unwrap().unwrap();
    assert_eq!(result.unwrap().all_text(), "live:b");
    assert_eq!(live_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        fallback_calls.load(Ordering::SeqCst),
        0,
        "the fallback must not run for a task-backed call"
    );
}

/// The same tool again, this time driving the fallback through an SEP-2322
/// MRTR round trip. `InputRequiredResult` from a synchronous `tools/call` is
/// only accepted by the router from a 2026-07-28 caller, so this is the one
/// case in the file that needs the final protocol rather than legacy.
#[tokio::test]
async fn a_live_plus_fallback_tool_serves_an_mrtr_round_trip_through_the_fallback() {
    let live_calls = Arc::new(AtomicUsize::new(0));
    let fallback_calls = Arc::new(AtomicUsize::new(0));
    let tool = multi_tool(live_calls.clone(), fallback_calls.clone());

    let router = McpRouter::new()
        .server_info("multi", "1.0.0")
        .task_store(Arc::new(MemoryTaskStore::new()))
        .tool(tool)
        .with_tasks();

    // Final protocol, but this client never declares Tasks, so the router
    // never elects a task for it: every call reaches the fallback.
    let client = McpClient::builder()
        .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
        .request_log_level(tower_mcp::protocol::LogLevel::Info)
        .connect_simple(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.discover("t", "1.0.0").await.expect("discover");

    let outcome =
        timed(client.call_tool_once("multi", json!({"value": "c", "ask": true}), None, None))
            .await
            .expect("tools/call");
    let required = outcome
        .as_input_required()
        .expect("the fallback asked for input");
    assert_eq!(required.request_state.as_deref(), Some("confirm"));
    assert_eq!(fallback_calls.load(Ordering::SeqCst), 1);

    let outcome = timed(client.call_tool_once(
        "multi",
        json!({"value": "c", "ask": true}),
        None,
        required.request_state.clone(),
    ))
    .await
    .expect("tools/call retry");
    let result = outcome.as_complete().expect("the retry completes");
    assert_eq!(result.all_text(), "resumed:c");
    assert_eq!(
        fallback_calls.load(Ordering::SeqCst),
        2,
        "both rounds go through the fallback"
    );
    assert_eq!(
        live_calls.load(Ordering::SeqCst),
        0,
        "the live handler must not run for a non-task call"
    );
}

/// Regression: a live-only tool (no fallback registered) keeps its existing
/// `TaskSupportMode::Required` contract. A plain call must still be rejected
/// with a clear protocol error before any handler runs, not panic reaching
/// for a synchronous or MRTR path that was never registered.
#[tokio::test]
async fn a_live_only_tool_still_rejects_a_plain_call_without_panicking() {
    let tool = ToolBuilder::new("live_only")
        .description("No fallback")
        .live_task_handler(|_task: TaskContext, _input: NoArgs| async move {
            Ok(TaskOutcome::Completed(CallToolResult::text(
                "should not run",
            )))
        })
        .build();

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("live-only", "1.0.0")
        .task_store(store.clone())
        .tool(tool)
        .with_tasks();

    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    let error = timed(client.call_tool("live_only", json!({})))
        .await
        .expect_err("a live-only tool has nothing to run for a plain call");
    assert!(
        error.to_string().contains("requires async task execution"),
        "got: {error}"
    );
}

/// `Tool::clone` and `Tool::with_name_prefix` must carry a live handler and a
/// fallback together, not just whichever one #1295 already covered alone.
/// Asserted by actually running both paths post-clone/prefix, the same
/// discipline the #1295 tests above use: checking that a field is non-`None`
/// would pass even if the clone were otherwise broken.
#[tokio::test]
async fn clone_and_prefix_carry_both_the_live_handler_and_the_fallback() {
    let tool = ToolBuilder::new("multi")
        .description("Live plus fallback")
        .live_task_handler(|_task: TaskContext, input: MultiInput| async move {
            Ok(TaskOutcome::Completed(CallToolResult::text(format!(
                "live:{}",
                input.value
            ))))
        })
        .fallback_handler(|input: MultiInput| async move {
            Ok(CallToolResult::text(format!("sync:{}", input.value)))
        })
        .build();

    let cloned = tool.clone();
    let prefixed = tool.with_name_prefix("ns");

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("multi", "1.0.0")
        .task_store(store.clone())
        .tool(cloned)
        .tool(prefixed)
        .with_tasks();

    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    for name in ["multi", "ns.multi"] {
        let result = timed(client.call_tool(name, json!({"value": "x"})))
            .await
            .unwrap_or_else(|e| panic!("plain call to {name} failed: {e}"));
        assert_eq!(
            result.all_text(),
            "sync:x",
            "fallback must survive for {name}"
        );

        let task_id = timed(client.call_tool_as_task(name, json!({"value": "x"}), None))
            .await
            .unwrap_or_else(|e| panic!("task call to {name} failed: {e}"))
            .task
            .task_id;
        await_status(&store, &task_id, TaskStatus::Completed).await;
        let (_, result, _) = store.get_task_result(&task_id).await.unwrap().unwrap();
        assert_eq!(
            result.unwrap().all_text(),
            "live:x",
            "live handler must survive for {name}"
        );
    }
}

/// `Tool::with_guard` on a live-plus-fallback tool must reject both paths.
/// Before this PR's fix, `with_guard` returned after guarding whichever of
/// `live_handler`/`service`/`mrtr_handler` it found first, which was
/// harmless while those fields were mutually exclusive but silently left a
/// coexisting fallback unguarded once they no longer were.
#[tokio::test]
async fn a_guard_on_a_live_plus_fallback_tool_rejects_both_paths() {
    let tool = ToolBuilder::new("multi")
        .description("Live plus fallback")
        .live_task_handler(|_task: TaskContext, _input: NoArgs| async move {
            Ok(TaskOutcome::Completed(CallToolResult::text(
                "should not run (live)",
            )))
        })
        .fallback_handler(|_input: NoArgs| async move {
            Ok(CallToolResult::text("should not run (fallback)"))
        })
        .build()
        .with_guard(|_req: &tower_mcp::ToolRequest| Err("nope".to_string()));

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("multi", "1.0.0")
        .task_store(store.clone())
        .tool(tool)
        .with_tasks();

    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    // The fallback path is rejected.
    let result = timed(client.call_tool("multi", json!({})))
        .await
        .expect("call");
    assert!(
        result.is_error,
        "the guard must reject the fallback path too"
    );
    assert!(result.all_text().contains("nope"));

    // The live path is rejected too.
    let task_id = timed(client.call_tool_as_task("multi", json!({}), None))
        .await
        .expect("task created")
        .task
        .task_id;
    await_status(&store, &task_id, TaskStatus::Completed).await;
    let (_, result, _) = store.get_task_result(&task_id).await.unwrap().unwrap();
    let result = result.expect("a rejected call still produces a result");
    assert!(result.is_error);
    assert!(result.all_text().contains("nope"));
}

// ============================================================================
// Live plus MRTR fallback: clone, prefix, and guard (#1340)
// ============================================================================
//
// The tests above pin `clone`/`with_name_prefix`/`with_guard` for a live
// handler paired with a *synchronous* fallback. `ToolBuilderWithLiveHandler::fallback_mrtr_handler`
// (#1246, shipped alongside `fallback_handler` in the same PR that landed
// `multi_tool` below) is a materially different branch of `Tool::with_guard`:
// finding an MRTR handler returns early, rather than falling through to the
// `match self.service.clone()` the synchronous fallback goes through. Nothing
// exercised clone/prefix/guard on that branch before.

/// The same discipline as `clone_and_prefix_carry_both_the_live_handler_and_the_fallback`
/// above, for the MRTR fallback rather than the synchronous one.
#[tokio::test]
async fn clone_and_prefix_carry_both_the_live_handler_and_the_mrtr_fallback() {
    let live_calls = Arc::new(AtomicUsize::new(0));
    let fallback_calls = Arc::new(AtomicUsize::new(0));
    let tool = multi_tool(live_calls.clone(), fallback_calls.clone());

    let cloned = tool.clone();
    let prefixed = tool.with_name_prefix("ns");

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("multi", "1.0.0")
        .task_store(store.clone())
        .tool(cloned)
        .tool(prefixed)
        .with_tasks();

    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    for name in ["multi", "ns.multi"] {
        let result = timed(client.call_tool(name, json!({"value": "x"})))
            .await
            .unwrap_or_else(|e| panic!("plain call to {name} failed: {e}"));
        assert_eq!(
            result.all_text(),
            "sync:x",
            "mrtr fallback must survive for {name}"
        );

        let task_id = timed(client.call_tool_as_task(name, json!({"value": "x"}), None))
            .await
            .unwrap_or_else(|e| panic!("task call to {name} failed: {e}"))
            .task
            .task_id;
        await_status(&store, &task_id, TaskStatus::Completed).await;
        let (_, result, _) = store.get_task_result(&task_id).await.unwrap().unwrap();
        assert_eq!(
            result.unwrap().all_text(),
            "live:x",
            "live handler must survive for {name}"
        );
    }
}

/// The same discipline as `a_guard_on_a_live_plus_fallback_tool_rejects_both_paths`
/// above, for the MRTR fallback rather than the synchronous one.
#[tokio::test]
async fn a_guard_on_a_live_plus_mrtr_fallback_tool_rejects_both_paths() {
    let tool = ToolBuilder::new("multi")
        .description("Live plus MRTR fallback")
        .live_task_handler(|_task: TaskContext, _input: NoArgs| async move {
            Ok(TaskOutcome::Completed(CallToolResult::text(
                "should not run (live)",
            )))
        })
        .fallback_mrtr_handler(|_ctx: RequestContext, _input: NoArgs| async move {
            Ok(RequestOutcome::Complete(CallToolResult::text(
                "should not run (fallback)",
            )))
        })
        .build()
        .with_guard(|_req: &tower_mcp::ToolRequest| Err("nope".to_string()));

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("multi", "1.0.0")
        .task_store(store.clone())
        .tool(tool)
        .with_tasks();

    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    // The fallback path is rejected.
    let result = timed(client.call_tool("multi", json!({})))
        .await
        .expect("call");
    assert!(
        result.is_error,
        "the guard must reject the mrtr fallback path too"
    );
    assert!(result.all_text().contains("nope"));

    // The live path is rejected too.
    let task_id = timed(client.call_tool_as_task("multi", json!({}), None))
        .await
        .expect("task created")
        .task
        .task_id;
    await_status(&store, &task_id, TaskStatus::Completed).await;
    let (_, result, _) = store.get_task_result(&task_id).await.unwrap().unwrap();
    let result = result.expect("a rejected call still produces a result");
    assert!(result.is_error);
    assert!(result.all_text().contains("nope"));
}

// ============================================================================
// Panic isolation across combined handlers (#1340)
// ============================================================================
//
// #1307 established panic containment for a live-only tool: the live branch
// gets its own `catch_unwind` boundary, independent of the one `invoke_tool`
// gives ordinary and replayed handlers. Neither boundary had been exercised
// on a tool that carries a live handler *and* a fallback, where a bug could
// plausibly wire the live branch's boundary to depend on the fallback being
// absent, or vice versa.

/// A panic in the live handler must not disturb the synchronous fallback on
/// the same tool, and a panic in the fallback must not disturb the live
/// handler on the same tool. Two tools, each panicking on one path and fine
/// on the other, so a failure to isolate the two shows up as the working
/// path also failing.
#[tokio::test]
async fn a_panicking_live_plus_fallback_tool_isolates_each_path() {
    let live_boom = ToolBuilder::new("live_boom")
        .description("Live handler panics, fallback is fine")
        .live_task_handler(|_task: TaskContext, _input: NoArgs| async move {
            panic!("live handler exploded");
            #[allow(unreachable_code)]
            Ok(TaskOutcome::Completed(CallToolResult::text("unreachable")))
        })
        .fallback_handler(|_input: NoArgs| async move { Ok(CallToolResult::text("fallback fine")) })
        .build();
    let fallback_boom = ToolBuilder::new("fallback_boom")
        .description("Fallback panics, live handler is fine")
        .live_task_handler(|_task: TaskContext, _input: NoArgs| async move {
            Ok(TaskOutcome::Completed(CallToolResult::text("live fine")))
        })
        .fallback_handler(|_input: NoArgs| async move {
            panic!("fallback exploded");
            #[allow(unreachable_code)]
            Ok(CallToolResult::text("unreachable"))
        })
        .build();

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("panic-multi", "1.0.0")
        .task_store(store.clone())
        .tool(live_boom)
        .tool(fallback_boom)
        .with_tasks()
        .catch_panics();

    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    let task_id = timed(client.call_tool_as_task("live_boom", json!({}), None))
        .await
        .expect("task created")
        .task
        .task_id;
    await_status(&store, &task_id, TaskStatus::Failed).await;

    // The fallback on the same tool is unaffected by the live panic.
    let result = timed(client.call_tool("live_boom", json!({})))
        .await
        .expect("call");
    assert_eq!(result.all_text(), "fallback fine");

    // The fallback panics on the other tool; its live path is unaffected.
    let result = timed(client.call_tool("fallback_boom", json!({})))
        .await
        .expect("call");
    assert!(
        result.is_error,
        "the caught fallback panic is an error result"
    );
    assert!(result.all_text().contains("panicked"));

    let task_id = timed(client.call_tool_as_task("fallback_boom", json!({}), None))
        .await
        .expect("task created")
        .task
        .task_id;
    await_status(&store, &task_id, TaskStatus::Completed).await;
    let (_, result, _) = store.get_task_result(&task_id).await.unwrap().unwrap();
    assert_eq!(result.unwrap().all_text(), "live fine");
}

/// The same isolation, for an MRTR fallback rather than a synchronous one.
#[tokio::test]
async fn a_panicking_live_plus_mrtr_fallback_tool_isolates_each_path() {
    let live_boom = ToolBuilder::new("live_boom_mrtr")
        .description("Live handler panics, MRTR fallback is fine")
        .live_task_handler(|_task: TaskContext, _input: NoArgs| async move {
            panic!("live handler exploded");
            #[allow(unreachable_code)]
            Ok(TaskOutcome::Completed(CallToolResult::text("unreachable")))
        })
        .fallback_mrtr_handler(|_ctx: RequestContext, _input: NoArgs| async move {
            Ok(RequestOutcome::Complete(CallToolResult::text(
                "fallback fine",
            )))
        })
        .build();
    let fallback_boom = ToolBuilder::new("fallback_boom_mrtr")
        .description("MRTR fallback panics, live handler is fine")
        .live_task_handler(|_task: TaskContext, _input: NoArgs| async move {
            Ok(TaskOutcome::Completed(CallToolResult::text("live fine")))
        })
        .fallback_mrtr_handler(|_ctx: RequestContext, _input: NoArgs| async move {
            panic!("fallback exploded");
            #[allow(unreachable_code)]
            Ok(RequestOutcome::Complete(CallToolResult::text(
                "unreachable",
            )))
        })
        .build();

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("panic-multi-mrtr", "1.0.0")
        .task_store(store.clone())
        .tool(live_boom)
        .tool(fallback_boom)
        .with_tasks()
        .catch_panics();

    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    let task_id = timed(client.call_tool_as_task("live_boom_mrtr", json!({}), None))
        .await
        .expect("task created")
        .task
        .task_id;
    await_status(&store, &task_id, TaskStatus::Failed).await;

    let result = timed(client.call_tool("live_boom_mrtr", json!({})))
        .await
        .expect("call");
    assert_eq!(result.all_text(), "fallback fine");

    let result = timed(client.call_tool("fallback_boom_mrtr", json!({})))
        .await
        .expect("call");
    assert!(result.is_error);
    assert!(result.all_text().contains("panicked"));

    let task_id = timed(client.call_tool_as_task("fallback_boom_mrtr", json!({}), None))
        .await
        .expect("task created")
        .task
        .task_id;
    await_status(&store, &task_id, TaskStatus::Completed).await;
    let (_, result, _) = store.get_task_result(&task_id).await.unwrap().unwrap();
    assert_eq!(result.unwrap().all_text(), "live fine");
}

// ============================================================================
// Cancellation: outcome path and registration ordering, hardened (#1340)
// ============================================================================

/// #1304 fixed a race between the completion write and a late cancellation;
/// `a_completion_is_not_overwritten_by_a_late_cancellation` above repeats the
/// race many times for confidence under scheduling variance. This is the
/// deterministic complement: with no interleaving at all, a cancellation
/// attempted strictly after the handler has already completed and the task
/// has reached its terminal state must never move that state.
#[tokio::test]
async fn cancelling_an_already_completed_task_does_not_change_its_terminal_state() {
    let tool = ToolBuilder::new("live")
        .description("Completes immediately")
        .live_task_handler(|_task: TaskContext, _input: NoArgs| async move {
            Ok(TaskOutcome::Completed(CallToolResult::text("done")))
        })
        .build();

    let store = Arc::new(MemoryTaskStore::new());
    let router = McpRouter::new()
        .server_info("live", "1.0.0")
        .task_store(store.clone())
        .tool(tool)
        .with_tasks();

    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");

    let task_id = client
        .call_tool_as_task("live", json!({}), None)
        .await
        .expect("task created")
        .task
        .task_id;
    // No race: wait for the task to fully complete (which also releases the
    // live registration, #1305) before even attempting a cancellation.
    await_status(&store, &task_id, TaskStatus::Completed).await;

    let cancellation = client.task_cancel(&task_id, None).await;
    assert!(
        cancellation.is_err(),
        "a completed task must refuse a cancellation, not silently accept one"
    );

    let task = store.get_task(&task_id).await.unwrap().unwrap();
    assert_eq!(
        task.status,
        TaskStatus::Completed,
        "the terminal state must not move once the outcome path has already \
         written it"
    );
    let (_, result, _) = store.get_task_result(&task_id).await.unwrap().unwrap();
    assert_eq!(
        result.unwrap().all_text(),
        "done",
        "the original result must survive a post-terminal cancellation attempt"
    );
}

/// #1304, startup window, hardened: `cancelling_before_the_handler_starts_is_still_observed`
/// above documents that a single attempt passes even against the old
/// ordering, since it does not reliably land in the gap between registering
/// the live handle and checking the store's cancellation token. Repeating
/// the same immediate-cancel sequence many times, each with a fresh router so
/// the runs cannot interfere with each other, raises the odds that at least
/// one round lands in that window without introducing a sleep that would
/// guarantee missing it.
#[tokio::test]
async fn cancelling_immediately_after_creation_is_observed_across_many_rounds() {
    for round in 0..30 {
        let tore_down = Arc::new(AtomicUsize::new(0));
        let counter = tore_down.clone();
        let tool = ToolBuilder::new("live")
            .description("Waits forever unless cancelled")
            .live_task_handler(move |task: TaskContext, _input: NoArgs| {
                let counter = counter.clone();
                async move {
                    let result = task.require_input(ask("never")).await;
                    counter.fetch_add(1, Ordering::SeqCst);
                    result?;
                    Ok(TaskOutcome::Completed(CallToolResult::text("unreachable")))
                }
            })
            .build();

        let store = Arc::new(MemoryTaskStore::new());
        let router = McpRouter::new()
            .server_info("live", "1.0.0")
            .task_store(store.clone())
            .tool(tool)
            .with_tasks();

        let client = McpClient::connect(ChannelTransport::new(router))
            .await
            .expect("connect");
        client.initialize("t", "1.0.0").await.expect("init");

        let task_id = client
            .call_tool_as_task("live", json!({}), None)
            .await
            .expect("task created")
            .task
            .task_id;

        // No sleep: cancel as soon as the handle exists.
        client.task_cancel(&task_id, None).await.expect("cancel");

        await_status(&store, &task_id, TaskStatus::Cancelled).await;
        assert_eq!(
            tore_down.load(Ordering::SeqCst),
            1,
            "round {round}: a cancel landing before registration must still \
             be observed once the handler starts, not lost in the gap #1304 closed"
        );
    }
}

// ============================================================================
// Resume handlers (#1425)
// ============================================================================
//
// A live future lives only in its process. These tests stand in for a restart
// with a second router on the same task store: its live registry is empty, so
// an answer to a task the first router parked finds nothing to wake, exactly
// as after a restart. The first router's future stays parked and is never
// woken, because every later request goes to the second router.

/// What the resume tests count and record.
#[derive(Clone, Default)]
struct ResumeProbe {
    live: Arc<AtomicUsize>,
    resume: Arc<AtomicUsize>,
    fallback: Arc<AtomicUsize>,
    guard: Arc<AtomicUsize>,
    /// `Debug` of every `TaskResume` the handler received.
    seen: Arc<std::sync::Mutex<Vec<String>>>,
}

#[derive(Clone, Copy)]
enum OnResume {
    /// Complete with what the handler recovered.
    Complete,
    /// Ask again, then complete.
    AskAgain,
    /// Panic.
    Panic,
}

/// A live tool that parks on `one`, with preparation metadata. `on_resume`
/// adds a resume handler; `fallback` adds an MRTR fallback.
fn resumable_tool(probe: &ResumeProbe, on_resume: Option<OnResume>, fallback: bool) -> Tool {
    let live = probe.live.clone();
    let builder = ToolBuilder::new("resumable")
        .description("Parks once; resumable after a restart")
        .live_task_handler(move |task: TaskContext, _input: serde_json::Value| {
            let live = live.clone();
            async move {
                live.fetch_add(1, Ordering::SeqCst);
                task.require_input(ask("one")).await?;
                Ok(TaskOutcome::Completed(CallToolResult::text("live")))
            }
        });
    let resume = probe.resume.clone();
    let seen = probe.seen.clone();
    let resume_handler =
        move |_ctx: RequestContext, task: TaskContext, resume_info: tower_mcp::TaskResume| {
            let resume = resume.clone();
            let seen = seen.clone();
            let on_resume = on_resume.expect("only registered with a behaviour");
            async move {
                resume.fetch_add(1, Ordering::SeqCst);
                seen.lock().unwrap().push(format!("{resume_info:?}"));
                assert_eq!(resume_info.task_id(), task.task_id());
                assert!(task.is_live(), "a resumed execution is live");
                let mut keys: Vec<_> = resume_info.input_responses().keys().cloned().collect();
                keys.sort();
                let run = resume_info
                    .meta()
                    .and_then(|meta| meta.get("run"))
                    .and_then(|run| run.as_str())
                    .unwrap_or("none")
                    .to_string();
                match on_resume {
                    OnResume::Complete => {}
                    OnResume::AskAgain => {
                        task.require_input(ask("two")).await?;
                        keys.push("two".to_string());
                    }
                    OnResume::Panic => panic!("resume handler exploded"),
                }
                Ok(TaskOutcome::Completed(CallToolResult::text(format!(
                    "resumed run={run} keys={}",
                    keys.join(",")
                ))))
            }
        };
    let tool = match (on_resume.is_some(), fallback) {
        (true, true) => {
            let calls = probe.fallback.clone();
            builder
                .fallback_mrtr_handler(move |_ctx: RequestContext, _input: serde_json::Value| {
                    let calls = calls.clone();
                    async move {
                        calls.fetch_add(1, Ordering::SeqCst);
                        Ok(RequestOutcome::Complete(CallToolResult::text("fallback")))
                    }
                })
                .resume_handler(resume_handler)
                .task_support(tower_mcp::protocol::TaskSupportMode::Required)
                .build()
        }
        (true, false) => builder.resume_handler(resume_handler).build(),
        (false, true) => {
            let calls = probe.fallback.clone();
            builder
                .fallback_mrtr_handler(move |_ctx: RequestContext, _input: serde_json::Value| {
                    let calls = calls.clone();
                    async move {
                        calls.fetch_add(1, Ordering::SeqCst);
                        Ok(RequestOutcome::Complete(CallToolResult::text("fallback")))
                    }
                })
                .task_support(tower_mcp::protocol::TaskSupportMode::Required)
                .build()
        }
        (false, false) => builder.build(),
    };
    tool.with_task_preparation(|_task: TaskContext, _args: serde_json::Value| async move {
        Ok(tower_mcp::TaskPreparation::new()
            .with_meta(json!({"run": "r-1"}).as_object().unwrap().clone()))
    })
}

fn resume_router(store: &Arc<MemoryTaskStore>, tool: Tool) -> McpRouter {
    McpRouter::new()
        .server_info("resume", "1.0.0")
        .task_store(store.clone())
        .tool(tool)
        .with_tasks()
}

async fn legacy_client(router: McpRouter) -> McpClient {
    let client = McpClient::connect(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.initialize("t", "1.0.0").await.expect("init");
    client
}

async fn final_client(router: McpRouter) -> McpClient {
    let client = McpClient::builder()
        .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap())
        .with_tasks()
        .connect_simple(ChannelTransport::new(router))
        .await
        .expect("connect");
    client.discover("t", "1.0.0").await.expect("discover");
    client
}

/// Create a `resumable` task with a secret argument and wait for it to park.
async fn park_resumable(
    client: &McpClient,
    final_protocol: bool,
    store: &MemoryTaskStore,
) -> String {
    let args = json!({"secret": "s3cr3t"});
    let task_id = if final_protocol {
        match client
            .call_tool_once_task_aware("resumable", args, None, None)
            .await
            .expect("tools/call")
        {
            tower_mcp::client::TaskAwareCallToolOutcome::Task(created) => {
                created.task.metadata.task_id
            }
            _ => panic!("expected a server-created task"),
        }
    } else {
        client
            .call_tool_as_task("resumable", args, None)
            .await
            .expect("task created")
            .task
            .task_id
    };
    await_status(store, &task_id, TaskStatus::InputRequired).await;
    task_id
}

async fn task_text(store: &MemoryTaskStore, task_id: &str) -> String {
    let (_, result, _) = store.get_task_result(task_id).await.unwrap().unwrap();
    result.expect("a completed task has a result").all_text()
}

/// The acceptance case: a live task parked by one process is answered after
/// a restart, and the resume handler, not the live handler or the fallback,
/// finishes it, without ever seeing the original arguments. Both protocol
/// revisions: the 2025-11-25 path used to leave the task working until its
/// TTL.
#[tokio::test]
async fn a_resume_handler_finishes_a_live_task_after_a_restart() {
    for final_protocol in [false, true] {
        let probe = ResumeProbe::default();
        let store = Arc::new(MemoryTaskStore::new());
        let connect = |router| async move {
            if final_protocol {
                final_client(router).await
            } else {
                legacy_client(router).await
            }
        };

        let first = connect(resume_router(
            &store,
            resumable_tool(&probe, Some(OnResume::Complete), true),
        ))
        .await;
        let task_id = park_resumable(&first, final_protocol, &store).await;
        let stored = store.resume_context(&task_id).await.unwrap().unwrap();
        assert_eq!(stored.arguments, serde_json::Value::Null);
        drop(first);

        let second = connect(resume_router(
            &store,
            resumable_tool(&probe, Some(OnResume::Complete), true),
        ))
        .await;
        answer(&second, &task_id, "one").await;
        await_status(&store, &task_id, TaskStatus::Completed).await;

        let text = task_text(&store, &task_id).await;
        assert_eq!(text, "resumed run=r-1 keys=one", "final={final_protocol}");
        assert_eq!(
            probe.live.load(Ordering::SeqCst),
            1,
            "live ran once, before"
        );
        assert_eq!(probe.resume.load(Ordering::SeqCst), 1);
        assert_eq!(
            probe.fallback.load(Ordering::SeqCst),
            0,
            "fallback never ran"
        );
        let seen = probe.seen.lock().unwrap().join(" ");
        assert!(seen.contains(&task_id), "{seen}");
        assert!(!seen.contains("s3cr3t") && !text.contains("s3cr3t"));
    }
}

/// A resumed execution is live: it can park again, a same-process answer
/// wakes it without a second resume, and the execution handle tracks it.
#[tokio::test]
async fn a_resumed_execution_parks_again_and_is_woken_in_process() {
    let probe = ResumeProbe::default();
    let store = Arc::new(MemoryTaskStore::new());
    let first = final_client(resume_router(
        &store,
        resumable_tool(&probe, Some(OnResume::AskAgain), false),
    ))
    .await;
    let task_id = park_resumable(&first, true, &store).await;
    drop(first);

    let router = resume_router(
        &store,
        resumable_tool(&probe, Some(OnResume::AskAgain), false),
    );
    let executions = router.live_task_execution_handle();
    let second = final_client(router).await;
    answer(&second, &task_id, "one").await;
    // Parked again, by the resume handler this time.
    for _ in 0..100 {
        if executions.active_task_ids() == vec![task_id.clone()] {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    await_status(&store, &task_id, TaskStatus::InputRequired).await;
    assert_eq!(executions.active_task_ids(), vec![task_id.clone()]);

    answer(&second, &task_id, "two").await;
    await_status(&store, &task_id, TaskStatus::Completed).await;
    assert_eq!(
        task_text(&store, &task_id).await,
        "resumed run=r-1 keys=one,two"
    );
    assert_eq!(
        probe.resume.load(Ordering::SeqCst),
        1,
        "woken, not resumed twice"
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), executions.drained())
        .await
        .expect("the resumed execution unregisters once terminal");
}

/// Cancelling a resumed execution parked for input ends it cancelled.
#[tokio::test]
async fn a_resumed_execution_can_be_cancelled() {
    let probe = ResumeProbe::default();
    let store = Arc::new(MemoryTaskStore::new());
    let first = final_client(resume_router(
        &store,
        resumable_tool(&probe, Some(OnResume::AskAgain), false),
    ))
    .await;
    let task_id = park_resumable(&first, true, &store).await;
    drop(first);

    let second = final_client(resume_router(
        &store,
        resumable_tool(&probe, Some(OnResume::AskAgain), false),
    ))
    .await;
    answer(&second, &task_id, "one").await;
    await_status(&store, &task_id, TaskStatus::InputRequired).await;
    second
        .task_cancel(&task_id, Some("stop".to_string()))
        .await
        .expect("cancel accepted");
    await_status(&store, &task_id, TaskStatus::Cancelled).await;
}

/// Without a resume handler, a live-only task answered after a restart fails
/// with an explicit error. It used to complete with `isError` and a message
/// about a missing synchronous handler.
#[tokio::test]
async fn a_live_only_task_without_a_resume_handler_fails_after_a_restart() {
    let probe = ResumeProbe::default();
    let store = Arc::new(MemoryTaskStore::new());
    let first = final_client(resume_router(&store, resumable_tool(&probe, None, false))).await;
    let task_id = park_resumable(&first, true, &store).await;
    drop(first);

    let second = final_client(resume_router(&store, resumable_tool(&probe, None, false))).await;
    answer(&second, &task_id, "one").await;
    await_status(&store, &task_id, TaskStatus::Failed).await;
    let (_, result, error) = store.get_task_result(&task_id).await.unwrap().unwrap();
    assert!(result.is_none());
    let error = error.expect("a structured failure");
    assert!(
        error.message.contains("no resume_handler"),
        "{}",
        error.message
    );
}

/// Without a resume handler, a live tool with a fallback keeps the replay it
/// had before: the fallback runs with null arguments.
#[tokio::test]
async fn a_live_tool_with_a_fallback_and_no_resume_handler_still_replays() {
    let probe = ResumeProbe::default();
    let store = Arc::new(MemoryTaskStore::new());
    let first = final_client(resume_router(&store, resumable_tool(&probe, None, true))).await;
    let task_id = park_resumable(&first, true, &store).await;
    drop(first);

    let second = final_client(resume_router(&store, resumable_tool(&probe, None, true))).await;
    answer(&second, &task_id, "one").await;
    await_status(&store, &task_id, TaskStatus::Completed).await;
    assert_eq!(task_text(&store, &task_id).await, "fallback");
    assert_eq!(probe.fallback.load(Ordering::SeqCst), 1);
}

/// A panicking resume handler fails the task instead of leaving it working.
#[tokio::test]
async fn a_panicking_resume_handler_fails_the_task() {
    let probe = ResumeProbe::default();
    let store = Arc::new(MemoryTaskStore::new());
    let first = final_client(resume_router(
        &store,
        resumable_tool(&probe, Some(OnResume::Panic), false),
    ))
    .await;
    let task_id = park_resumable(&first, true, &store).await;
    drop(first);

    let second = final_client(
        resume_router(&store, resumable_tool(&probe, Some(OnResume::Panic), false)).catch_panics(),
    )
    .await;
    answer(&second, &task_id, "one").await;
    await_status(&store, &task_id, TaskStatus::Failed).await;
}

/// Nesting and cloning carry the resume handler, and a guard does not run on
/// resume: resuming is not a new invocation.
#[tokio::test]
async fn nest_and_guard_carry_the_resume_handler_without_guarding_it() {
    let probe = ResumeProbe::default();
    let store = Arc::new(MemoryTaskStore::new());
    let build = |probe: &ResumeProbe| {
        let guard_calls = probe.guard.clone();
        let tool = resumable_tool(probe, Some(OnResume::Complete), false)
            .with_guard(move |_req: &tower_mcp::ToolRequest| {
                guard_calls.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .clone();
        McpRouter::new()
            .server_info("outer", "1.0.0")
            .task_store(store.clone())
            .nest(
                "inner",
                McpRouter::new().server_info("inner", "1.0.0").tool(tool),
            )
            .with_tasks()
    };

    let first = final_client(build(&probe)).await;
    let task_id = match first
        .call_tool_once_task_aware("inner.resumable", json!({}), None, None)
        .await
        .expect("tools/call")
    {
        tower_mcp::client::TaskAwareCallToolOutcome::Task(created) => created.task.metadata.task_id,
        _ => panic!("expected a server-created task"),
    };
    await_status(&store, &task_id, TaskStatus::InputRequired).await;
    drop(first);
    let guarded_before = probe.guard.load(Ordering::SeqCst);
    assert!(guarded_before >= 1, "the guard ran on the original call");

    let second = final_client(build(&probe)).await;
    answer(&second, &task_id, "one").await;
    await_status(&store, &task_id, TaskStatus::Completed).await;
    assert_eq!(probe.resume.load(Ordering::SeqCst), 1);
    assert_eq!(
        probe.guard.load(Ordering::SeqCst),
        guarded_before,
        "the guard does not run on resume"
    );
}
