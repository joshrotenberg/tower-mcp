//! An ended session leaves nothing behind in the dynamic registries (#1772).
//!
//! Each session registers a notification sender with every dynamic registry on
//! its router, and a task forwards what arrives to the session's SSE channel.
//! These tests end sessions in each way a session can end and check that the
//! task let go of its receiver and that the registries dropped the senders.
//!
//! The clock is paused, so [`RELEASE_TIMEOUT`] only fires once every task is
//! idle: a sender that is never released fails the test at once, and a slow
//! machine cannot fail it.

use super::session::*;
use super::*;
use crate::context::NotificationSender;
use crate::registry::{
    DynamicPromptRegistry, DynamicResourceRegistry, DynamicResourceTemplateRegistry,
    DynamicToolRegistry,
};
use crate::session_store::{MemorySessionStore, SessionRecord, SessionStore};
use axum::body::Body;
use axum::http::Request;
use futures::FutureExt;
use tower::ServiceExt;

const RELEASE_TIMEOUT: Duration = Duration::from_secs(10);

struct Registries {
    tools: DynamicToolRegistry,
    prompts: DynamicPromptRegistry,
    resources: DynamicResourceRegistry,
    templates: DynamicResourceTemplateRegistry,
}

impl Registries {
    fn senders(&self) -> [(&'static str, Vec<NotificationSender>); 4] {
        [
            ("tools", self.tools.notification_senders()),
            ("prompts", self.prompts.notification_senders()),
            ("resources", self.resources.notification_senders()),
            ("templates", self.templates.notification_senders()),
        ]
    }

    /// Broadcast one list change from every registry.
    fn broadcast(&self) {
        self.tools.replace_all([]);
        self.prompts.replace_all([]);
        self.resources.replace_all([]);
        self.templates.replace_all([]);
    }
}

struct Server {
    router: McpRouter,
    app: Router,
    handle: SessionHandle,
    registries: Registries,
    records: Arc<MemorySessionStore>,
    /// Senders the transport itself registers, for its own lifetime.
    baseline: usize,
}

impl Server {
    fn new(config: SessionConfig) -> Self {
        let router = McpRouter::new().server_info("release", "0.0.0");
        let (router, tools) = router.with_dynamic_tools();
        let (router, prompts) = router.with_dynamic_prompts();
        let (router, resources) = router.with_dynamic_resources();
        let (router, templates) = router.with_dynamic_resource_templates();
        let registries = Registries {
            tools,
            prompts,
            resources,
            templates,
        };
        let records = Arc::new(MemorySessionStore::new());
        let (app, handle) = HttpTransport::new(router.clone())
            .session_config(config)
            .session_store(records.clone())
            .into_router_with_handle();
        let baseline = registries.tools.notification_senders().len();
        Self {
            router,
            app,
            handle,
            registries,
            records,
            baseline,
        }
    }

    async fn post(&self, session_id: Option<&str>, body: serde_json::Value) -> Response {
        let mut request = Request::builder()
            .method("POST")
            .uri("/")
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream");
        if let Some(id) = session_id {
            request = request.header(MCP_SESSION_ID_HEADER, id);
        }
        let request = request.body(Body::from(body.to_string())).unwrap();
        self.app.clone().oneshot(request).await.unwrap()
    }

    async fn initialize(&self) -> Response {
        self.post(
            None,
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-11-25",
                    "capabilities": {},
                    "clientInfo": {"name": "test", "version": "0"}
                }
            }),
        )
        .await
    }

    async fn new_session(&self) -> String {
        let response = self.initialize().await;
        assert_eq!(response.status(), StatusCode::OK);
        response.headers()[MCP_SESSION_ID_HEADER]
            .to_str()
            .unwrap()
            .to_string()
    }

    /// Make a session live here from a record another instance stored.
    async fn restored_session(&self, id: &str) -> String {
        let mut record = SessionRecord::new(id, "2025-11-25", Duration::from_secs(3600));
        self.records.create(&mut record).await.unwrap();
        let response = self
            .post(
                Some(id),
                serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}),
            )
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        id.to_string()
    }

    async fn live(&self, id: &str) -> Arc<Session> {
        self.handle.store.sessions.read().await[id].clone()
    }

    async fn delete(&self, id: &str) {
        let request = Request::builder()
            .method("DELETE")
            .uri("/")
            .header(MCP_SESSION_ID_HEADER, id)
            .body(Body::empty())
            .unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    /// Wait until every session sender but the first `live` has lost its
    /// receiver, then check that a broadcast leaves only the live ones.
    async fn assert_only_live_senders_remain(&self, live: usize, context: &str) {
        let expected = self.baseline + live;
        for (registry, senders) in self.registries.senders() {
            for sender in senders.into_iter().skip(expected) {
                tokio::time::timeout(RELEASE_TIMEOUT, sender.closed())
                    .await
                    .unwrap_or_else(|_| {
                        panic!("{context}: an ended session still holds its {registry} receiver")
                    });
            }
        }
        self.registries.broadcast();
        for (registry, senders) in self.registries.senders() {
            assert_eq!(
                senders.len(),
                expected,
                "{context}: the {registry} registry still holds senders of ended sessions"
            );
        }
    }
}

fn session_sender(session: &Session) -> NotificationSender {
    match &session.service_source {
        SessionServiceSource::Router { router, .. } => {
            router.notification_sender().unwrap().clone()
        }
        SessionServiceSource::Boxed(_) => unreachable!("these sessions are router-backed"),
    }
}

#[derive(Debug, Clone, Copy)]
enum Origin {
    New,
    Restored,
}

#[derive(Debug, Clone, Copy)]
enum End {
    Delete,
    Expire,
    Terminate,
    /// Dropped without its `terminated` token firing.
    Drop,
}

#[tokio::test(start_paused = true)]
async fn ended_sessions_leave_no_registry_senders() {
    const SESSIONS: usize = 5;
    for origin in [Origin::New, Origin::Restored] {
        for end in [End::Delete, End::Expire, End::Terminate, End::Drop] {
            let context = format!("{origin:?} sessions, {end:?}");
            let server = Server::new(match end {
                End::Expire => SessionConfig::with_ttl(Duration::ZERO),
                _ => SessionConfig::default(),
            });

            let mut ids = Vec::new();
            for n in 0..SESSIONS {
                ids.push(match origin {
                    Origin::New => server.new_session().await,
                    Origin::Restored => server.restored_session(&format!("restored-{n}")).await,
                });
            }
            for (registry, senders) in server.registries.senders() {
                assert_eq!(
                    senders.len(),
                    server.baseline + SESSIONS,
                    "{context}: every live session registers with the {registry} registry"
                );
            }

            match end {
                End::Delete => {
                    for id in &ids {
                        server.delete(id).await;
                    }
                }
                End::Expire => {
                    // A zero TTL expires a session at the next clock tick.
                    while server.handle.session_count().await > 0 {
                        server.handle.store.cleanup_expired().await;
                    }
                }
                End::Terminate => {
                    for id in &ids {
                        assert!(server.handle.terminate_session(id).await);
                    }
                }
                End::Drop => server.handle.store.sessions.write().await.clear(),
            }

            server.assert_only_live_senders_remain(0, &context).await;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_rejected_initialize_leaves_no_registry_senders() {
    let server = Server::new(SessionConfig::default());
    for _ in 0..5 {
        // No params: the session is created ahead of dispatch, then dropped.
        let response = server
            .post(
                None,
                serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize"}),
            )
            .await;
        assert!(response.headers().get(MCP_SESSION_ID_HEADER).is_none());
    }
    assert_eq!(server.handle.session_count().await, 0);
    server
        .assert_only_live_senders_remain(0, "rejected initialize")
        .await;
}

/// Guards existing behavior rather than the #1772 fix: the limit is checked
/// before a session is built, so a refused one never registered a sender.
#[tokio::test(start_paused = true)]
async fn sessions_over_the_limit_leave_no_registry_senders() {
    let server = Server::new(SessionConfig::default().max_sessions(1));
    server.new_session().await;
    for _ in 0..5 {
        let response = server.initialize().await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    }
    server
        .assert_only_live_senders_remain(1, "over max_sessions")
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_session_that_is_never_stored_is_released_on_drop() {
    let server = Server::new(SessionConfig::default());
    let session = Session::new(
        server.router.with_fresh_session(),
        false,
        identity_factory(),
        Arc::new(crate::event_store::MemoryEventStore::new()),
    );
    assert_eq!(
        server.registries.tools.notification_senders().len(),
        server.baseline + 1
    );

    drop(session);

    server
        .assert_only_live_senders_remain(0, "never stored")
        .await;
}

#[tokio::test(start_paused = true)]
async fn live_sessions_still_receive_list_changes_after_others_end() {
    let server = Server::new(SessionConfig::default());
    let survivors = [
        server.new_session().await,
        server.restored_session("restored").await,
    ];
    let mut streams = Vec::new();
    for id in &survivors {
        streams.push(server.live(id).await.notifications_tx.subscribe());
    }
    for _ in 0..3 {
        let id = server.new_session().await;
        server.delete(&id).await;
    }

    // Broadcasts one change from each of the four registries.
    server
        .assert_only_live_senders_remain(survivors.len(), "survivors")
        .await;

    for stream in &mut streams {
        let mut methods = Vec::new();
        for _ in 0..4 {
            let frame = tokio::time::timeout(RELEASE_TIMEOUT, stream.recv())
                .await
                .expect("a live session stopped receiving list changes")
                .unwrap();
            let frame: serde_json::Value = serde_json::from_str(&frame).unwrap();
            methods.push(frame["method"].as_str().unwrap().to_string());
        }
        assert_eq!(
            methods,
            [
                "notifications/tools/list_changed",
                "notifications/prompts/list_changed",
                "notifications/resources/list_changed",
                "notifications/resources/list_changed",
            ]
        );
    }
}

/// End a session without yielding, so that no other task, the forwarder
/// included, can run between what the test did before and the end.
fn end_without_yielding(server: &Server, id: &str) {
    assert_eq!(
        server.handle.terminate_session(id).now_or_never(),
        Some(true),
        "ending the session had to wait, so the forwarder may have run first"
    );
}

#[tokio::test(start_paused = true)]
async fn a_notification_sent_after_the_end_is_refused() {
    let server = Server::new(SessionConfig::default());
    let id = server.new_session().await;
    let sender = session_sender(&*server.live(&id).await);
    assert!(server.handle.terminate_session(&id).await);

    tokio::time::timeout(RELEASE_TIMEOUT, sender.closed())
        .await
        .expect("the ended session kept its receiver");
    assert!(
        sender
            .send(ServerNotification::ToolsListChanged)
            .await
            .is_err()
    );
}

#[tokio::test(start_paused = true)]
async fn a_sender_waiting_on_a_full_queue_is_released_by_the_end() {
    let server = Server::new(SessionConfig::default());
    let id = server.new_session().await;
    let sender = session_sender(&*server.live(&id).await);
    while sender
        .try_send(ServerNotification::ToolsListChanged)
        .is_ok()
    {}
    let mut waiting = std::pin::pin!(sender.send(ServerNotification::ToolsListChanged));
    assert!(
        waiting.as_mut().now_or_never().is_none(),
        "the queue is full, so the sender has to wait"
    );
    end_without_yielding(&server, &id);

    let sent = tokio::time::timeout(RELEASE_TIMEOUT, waiting)
        .await
        .expect("a sender waiting on an ended session hung");
    assert!(sent.is_err());
    tokio::time::timeout(RELEASE_TIMEOUT, sender.closed())
        .await
        .expect("the ended session kept its receiver");
}

/// The GET stream ends on the same token as the forwarder, so nothing could
/// deliver what is still queued by then. The stream is not polled until the
/// forwarder is done, so anything it forwarded would still be pending.
#[tokio::test(start_paused = true)]
async fn notifications_queued_at_the_end_are_discarded() {
    let server = Server::new(SessionConfig::default());
    let id = server.new_session().await;
    let session = server.live(&id).await;
    let sender = session_sender(&session);
    let request = Request::builder()
        .uri("/")
        .header("Accept", "text/event-stream")
        .header(MCP_SESSION_ID_HEADER, &id)
        .body(Body::empty())
        .unwrap();
    let stream = server.app.clone().oneshot(request).await.unwrap();
    assert_eq!(stream.status(), StatusCode::OK);
    for _ in 0..5 {
        sender
            .try_send(ServerNotification::ToolsListChanged)
            .unwrap();
    }
    end_without_yielding(&server, &id);

    tokio::time::timeout(RELEASE_TIMEOUT, sender.closed())
        .await
        .expect("the ended session kept its receiver");
    // Paused clock: returns once the forwarder has nothing left to do.
    tokio::time::sleep(RELEASE_TIMEOUT).await;
    assert_eq!(session.notifications_tx.receiver_count(), 1);
    assert_eq!(session.notifications_tx.len(), 0);
    let body = axum::body::to_bytes(stream.into_body(), usize::MAX);
    let body = tokio::time::timeout(RELEASE_TIMEOUT, body)
        .await
        .expect("the GET stream outlived its session")
        .unwrap();
    assert!(body.is_empty(), "{body:?}");
}
