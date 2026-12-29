//! Restore, auto-reinitialization, refresh and removal of one session ID
//! exclude each other, and none of them can be left half done (#1773).
//!
//! The stores here park one call until the test lets it go, which holds an
//! operation at a chosen point while another one is attempted. Most tests run
//! on a paused clock: a 1 ms sleep then returns once every task is idle, so
//! "still waiting" is exact, and a wait that ends at the store timeout ends
//! at exactly that time.

use super::session::*;
use super::*;
use crate::event_store::{EventRecord, EventStore, MemoryEventStore};
use crate::session_store::{MemorySessionStore, SessionRecord, SessionStore};
use axum::body::Body;
use axum::http::Request;
use tokio::sync::Semaphore;
use tower::ServiceExt;

const SESSION_ID: &str = "stored-session";
const SETTLE_BOUND: Duration = Duration::from_secs(10);

/// Parks the next call that passes through it, once armed.
struct Gate {
    armed: std::sync::atomic::AtomicBool,
    started: Semaphore,
    allow: Semaphore,
}

impl Gate {
    fn new() -> Self {
        Self {
            armed: false.into(),
            started: Semaphore::new(0),
            allow: Semaphore::new(0),
        }
    }

    fn arm(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }

    async fn pass(&self) {
        if self.armed.swap(false, Ordering::SeqCst) {
            self.started.add_permits(1);
            Self::take(&self.allow).await;
        }
    }

    /// Wait until a call is parked here.
    async fn reached(&self) {
        Self::take(&self.started).await;
    }

    fn open(&self) {
        self.allow.add_permits(1);
    }

    async fn take(semaphore: &Semaphore) {
        semaphore
            .acquire()
            .await
            .expect("test semaphore should remain open")
            .forget();
    }
}

/// A [`MemorySessionStore`] with gates, which like any store that keeps
/// expired records gives a new record another ID when its own is taken.
struct TestSessionStore {
    inner: MemorySessionStore,
    /// Parks `create` before it writes.
    create: Gate,
    /// Parks `save` before it writes.
    save: Gate,
    /// Parks `load` after it read the record.
    load: Gate,
    /// Parks `delete` before it removes anything.
    delete: Gate,
    /// Makes the next `load` miss, as if the record were written just after.
    hide_next_load: std::sync::atomic::AtomicBool,
}

impl TestSessionStore {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: MemorySessionStore::new(),
            create: Gate::new(),
            save: Gate::new(),
            load: Gate::new(),
            delete: Gate::new(),
            hide_next_load: false.into(),
        })
    }

    async fn seed(&self, record: &SessionRecord) {
        self.inner.save(record).await.unwrap();
    }

    async fn stored(&self, id: &str) -> Option<SessionRecord> {
        self.inner.load(id).await.unwrap()
    }
}

#[async_trait::async_trait]
impl SessionStore for TestSessionStore {
    async fn create(&self, record: &mut SessionRecord) -> crate::session_store::Result<()> {
        self.create.pass().await;
        self.inner.create(record).await
    }

    async fn save(&self, record: &SessionRecord) -> crate::session_store::Result<()> {
        self.save.pass().await;
        self.inner.save(record).await
    }

    async fn load(&self, id: &str) -> crate::session_store::Result<Option<SessionRecord>> {
        if self.hide_next_load.swap(false, Ordering::SeqCst) {
            return Ok(None);
        }
        let record = self.inner.load(id).await;
        self.load.pass().await;
        record
    }

    async fn delete(&self, id: &str) -> crate::session_store::Result<()> {
        self.delete.pass().await;
        self.inner.delete(id).await
    }
}

struct TestEventStore {
    inner: MemoryEventStore,
    replay: Gate,
    purge: Gate,
    fail_next_replay: std::sync::atomic::AtomicBool,
    fail_next_purge: std::sync::atomic::AtomicBool,
}

impl TestEventStore {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: MemoryEventStore::new(),
            replay: Gate::new(),
            purge: Gate::new(),
            fail_next_replay: false.into(),
            fail_next_purge: false.into(),
        })
    }
}

#[async_trait::async_trait]
impl EventStore for TestEventStore {
    async fn append(&self, session_id: &str, event: EventRecord) -> crate::event_store::Result<()> {
        self.inner.append(session_id, event).await
    }

    async fn replay_after(
        &self,
        session_id: &str,
        after_id: u64,
    ) -> crate::event_store::Result<Vec<EventRecord>> {
        self.replay.pass().await;
        if self.fail_next_replay.swap(false, Ordering::SeqCst) {
            return Err(crate::event_store::EventStoreError::Backend("down".into()));
        }
        self.inner.replay_after(session_id, after_id).await
    }

    async fn purge_session(&self, session_id: &str) -> crate::event_store::Result<()> {
        self.purge.pass().await;
        if self.fail_next_purge.swap(false, Ordering::SeqCst) {
            return Err(crate::event_store::EventStoreError::Backend("down".into()));
        }
        self.inner.purge_session(session_id).await
    }
}

const BOUND: Duration = Duration::from_millis(50);

fn record_for(id: &str) -> SessionRecord {
    SessionRecord::new(id, "2025-11-25", Duration::from_secs(3600))
}

fn live_record() -> SessionRecord {
    record_for(SESSION_ID)
}

/// A record whose expiry has passed but which the store still holds.
fn expired_record() -> SessionRecord {
    let mut record = live_record();
    record.expires_at = std::time::SystemTime::UNIX_EPOCH;
    record
}

fn transport(store: &Arc<TestSessionStore>, events: &Arc<TestEventStore>) -> HttpTransport {
    HttpTransport::new(McpRouter::new().server_info("test-server", "1.0.0"))
        .disable_origin_validation()
        .session_store(store.clone())
        .event_store(events.clone())
}

async fn send(app: &Router, method: &str, id: &str) -> StatusCode {
    respond(app, method, id).await.status()
}

async fn respond(app: &Router, method: &str, id: &str) -> Response {
    let builder = Request::builder()
        .method(method)
        .uri("/")
        .header(MCP_SESSION_ID_HEADER, id);
    let request = if method == "POST" {
        builder
            .header("Content-Type", "application/json")
            .body(Body::from(
                serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}).to_string(),
            ))
    } else {
        builder
            .header(header::ACCEPT, "text/event-stream")
            .body(Body::empty())
    }
    .unwrap();
    app.clone().oneshot(request).await.unwrap()
}

/// Send a request that has to give up at the store timeout, [`BOUND`] here:
/// it is answered 503 at that moment, not earlier and not later.
async fn assert_unavailable_at_the_bound(app: &Router, method: &str) {
    let started = tokio::time::Instant::now();
    let status = tokio::time::timeout(SETTLE_BOUND, send(app, method, SESSION_ID))
        .await
        .expect("a stuck store must not hold the request");
    assert_eq!(
        (status, started.elapsed()),
        (StatusCode::SERVICE_UNAVAILABLE, BOUND),
        "{method}"
    );
}

fn spawn_send(app: &Router, method: &'static str) -> tokio::task::JoinHandle<StatusCode> {
    let app = app.clone();
    tokio::spawn(async move { send(&app, method, SESSION_ID).await })
}

/// Wait until no session ID has an operation registered.
async fn operations_settle(handle: &SessionHandle) {
    tokio::time::timeout(SETTLE_BOUND, async {
        while handle.store.busy_operations() > 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("every session operation must finish and release its lock");
}

/// The session is gone for good: nothing live, nothing stored, no lock held,
/// and its ID answers 404.
async fn assert_deleted(app: &Router, handle: &SessionHandle, store: &TestSessionStore) {
    assert_eq!(send(app, "POST", SESSION_ID).await, StatusCode::NOT_FOUND);
    assert!(store.stored(SESSION_ID).await.is_none(), "record came back");
    assert_eq!(store.inner.len().await, 0);
    assert_eq!(handle.session_count().await, 0);
    assert_eq!(handle.store.busy_operations(), 0);
}

/// The test #1773 asks for. A restore is parked in `replay_after` when the
/// DELETE arrives. The DELETE waits for the restore, then removes what it
/// restored, so the restore cannot write the record back afterwards.
#[tokio::test(start_paused = true)]
async fn delete_during_a_restore_parked_in_replay_leaves_no_session() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&live_record()).await;
    let (app, handle) = transport(&store, &events).into_router_with_handle();

    events.replay.arm();
    let restore = spawn_send(&app, "POST");
    events.replay.reached().await;

    let delete = spawn_send(&app, "DELETE");
    tokio::time::sleep(Duration::from_millis(1)).await;
    assert!(
        !delete.is_finished(),
        "DELETE must not complete while the restore of the same ID is in flight"
    );
    events.replay.open();

    assert_eq!(restore.await.unwrap(), StatusCode::OK);
    assert_eq!(delete.await.unwrap(), StatusCode::OK);
    assert_deleted(&app, &handle, &store).await;
}

/// The earlier window in #1773: the restore has loaded the record but has not
/// inserted the live session yet. A DELETE cannot finish in between and leave
/// a live session with no record.
#[tokio::test(start_paused = true)]
async fn delete_between_record_load_and_live_insert_leaves_no_session() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&live_record()).await;
    let (app, handle) = transport(&store, &events).into_router_with_handle();

    store.load.arm();
    let restore = spawn_send(&app, "POST");
    store.load.reached().await;
    assert_eq!(handle.session_count().await, 0, "not inserted yet");

    let delete = spawn_send(&app, "DELETE");
    tokio::time::sleep(Duration::from_millis(1)).await;
    assert!(
        !delete.is_finished(),
        "DELETE must not complete between the record load and the live insert"
    );
    store.load.open();

    assert_eq!(restore.await.unwrap(), StatusCode::OK);
    assert_deleted_after(delete, &app, &handle, &store).await;
}

async fn assert_deleted_after(
    delete: tokio::task::JoinHandle<StatusCode>,
    app: &Router,
    handle: &SessionHandle,
    store: &TestSessionStore,
) {
    assert_eq!(delete.await.unwrap(), StatusCode::OK);
    assert_deleted(app, handle, store).await;
}

/// F4, F5: an ID whose record has expired but is still in the store is not
/// taken over. The client is told to initialize a new session, the record the
/// store redirected to another ID is rolled back, and the old record and its
/// event log are left as they were.
#[tokio::test]
async fn auto_reinit_does_not_take_an_id_held_by_an_expired_record() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    let mut expired = expired_record();
    expired.principal = Some("alice".into());
    store.seed(&expired).await;
    events
        .inner
        .append(SESSION_ID, EventRecord::new(1, "for alice"))
        .await
        .unwrap();
    let (app, handle) = transport(&store, &events)
        .auto_reinitialize_sessions(true)
        .into_router_with_handle();

    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::NOT_FOUND);
    assert_eq!(handle.session_count().await, 0);
    assert_eq!(handle.store.busy_operations(), 0);
    assert_eq!(store.inner.len().await, 1, "a reassigned record was left");
    assert!(
        store.stored(SESSION_ID).await.is_none(),
        "the expired record was replaced by a current one"
    );
    assert_eq!(events.inner.total_events().await, 1);
}

/// F4: the ID can also be taken because another instance created the session
/// after this one looked. That is answered 404 too, the record is left as it
/// is, and the next request restores the session from it.
#[tokio::test]
async fn auto_reinit_leaves_a_record_created_since_the_lookup() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&live_record()).await;
    let (app, handle) = transport(&store, &events)
        .auto_reinitialize_sessions(true)
        .into_router_with_handle();

    store.hide_next_load.store(true, Ordering::SeqCst);
    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::NOT_FOUND);
    assert_eq!(handle.session_count().await, 0);
    let record = store.stored(SESSION_ID).await.unwrap();
    assert!(record.client_info.is_none(), "the record was overwritten");
    assert_eq!(store.inner.len().await, 1, "a reassigned record was left");

    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::OK);
    let record = store.stored(SESSION_ID).await.unwrap();
    assert!(record.client_info.is_none(), "restored, not recreated");
}

/// F4: as above, when that record belongs to someone else. The caller gets
/// nothing on either attempt and the record is untouched.
#[tokio::test]
async fn auto_reinit_does_not_take_over_another_principals_record() {
    let store = TestSessionStore::new();
    let mut record = live_record();
    record.principal = Some("alice".into());
    store.seed(&record).await;
    let registry = SessionRegistry::new(
        SessionConfig::default(),
        false,
        store.clone(),
        Arc::new(MemoryEventStore::new()),
        ServiceSource::Router {
            router: McpRouter::new(),
            factory: crate::transport::service::identity_factory(),
        },
        true,
    );

    store.hide_next_load.store(true, Ordering::SeqCst);
    let bob = SessionPrincipal::Resolved(Some("bob".into()));
    for attempt in ["record hidden from the lookup", "record visible"] {
        assert!(
            registry.get(SESSION_ID, &bob).await.unwrap().is_none(),
            "{attempt}"
        );
        assert!(registry.sessions.read().await.is_empty(), "{attempt}");
    }
    assert_eq!(registry.busy_operations(), 0);
    let stored = store.stored(SESSION_ID).await.unwrap();
    assert_eq!(stored.principal.as_deref(), Some("alice"));
    assert_eq!(store.inner.len().await, 1, "a reassigned record was left");
}

/// F5: a free ID can still have an event log, from a session whose record is
/// gone. The auto-reinitialized session does not inherit it.
#[tokio::test]
async fn auto_reinit_purges_the_event_log_left_under_a_free_id() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    events
        .inner
        .append(SESSION_ID, EventRecord::new(7, "for the earlier session"))
        .await
        .unwrap();
    let (app, handle) = transport(&store, &events)
        .auto_reinitialize_sessions(true)
        .into_router_with_handle();

    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::OK);
    assert_eq!(events.inner.total_events().await, 0);
    let replayed = events.inner.replay_after(SESSION_ID, 0).await.unwrap();
    assert!(replayed.is_empty(), "{replayed:?}");
    let session = handle.store.sessions.read().await[SESSION_ID].clone();
    assert_eq!(session.next_event_id(), 1);
}

/// F5: if that log cannot be purged, the ID is not handed out. The record
/// just created is rolled back and the request can be retried.
#[tokio::test]
async fn auto_reinit_fails_when_the_old_event_log_cannot_be_purged() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    events
        .inner
        .append(SESSION_ID, EventRecord::new(7, "for the earlier session"))
        .await
        .unwrap();
    let (app, handle) = transport(&store, &events)
        .auto_reinitialize_sessions(true)
        .into_router_with_handle();

    events.fail_next_purge.store(true, Ordering::SeqCst);
    assert_eq!(
        send(&app, "POST", SESSION_ID).await,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(handle.session_count().await, 0);
    assert_eq!(store.inner.len().await, 0, "the record was not rolled back");
    assert_eq!(handle.store.busy_operations(), 0);

    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::OK);
    assert_eq!(events.inner.total_events().await, 0);
}

/// The caller disconnects while the record the store redirected to another ID
/// is being rolled back. The rollback still finishes, with the ID locked
/// until it has: the redirected record is gone and nothing else changed.
#[tokio::test]
async fn abandoned_auto_reinit_finishes_its_rollback() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&expired_record()).await;
    let (app, handle) = transport(&store, &events)
        .auto_reinitialize_sessions(true)
        .into_router_with_handle();

    store.delete.arm();
    let request = spawn_send(&app, "POST");
    store.delete.reached().await;
    assert_eq!(
        store.inner.len().await,
        2,
        "the expired record and the redirected one"
    );
    request.abort();
    assert!(request.await.unwrap_err().is_cancelled());
    assert_eq!(
        handle.store.busy_operations(),
        1,
        "the rollback keeps the lock after its caller is gone"
    );
    store.delete.open();

    operations_settle(&handle).await;
    assert_eq!(store.inner.len().await, 1, "the redirected record remains");
    assert!(store.stored(SESSION_ID).await.is_none());
    assert_eq!(handle.session_count().await, 0);
    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::NOT_FOUND);
}

/// The caller disconnects while the store is still writing the record. The
/// write is not interrupted and the lock is released when it ends.
#[tokio::test]
async fn abandoned_auto_reinit_finishes_its_store_write() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    let (app, handle) = transport(&store, &events)
        .auto_reinitialize_sessions(true)
        .into_router_with_handle();

    store.create.arm();
    let request = spawn_send(&app, "POST");
    store.create.reached().await;
    request.abort();
    assert!(request.await.unwrap_err().is_cancelled());
    assert_eq!(handle.store.busy_operations(), 1);
    store.create.open();

    operations_settle(&handle).await;
    assert!(store.stored(SESSION_ID).await.is_some());
    assert_eq!(store.inner.len().await, 1);
    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::OK);
}

/// F3, claim path: a `create` that outlasts the store timeout is not dropped.
/// The caller gets 503, and so does the next request, which waits for the
/// lock. When the create lands on a reassigned ID after all, the rollback
/// still runs.
#[tokio::test(start_paused = true)]
async fn a_create_that_times_out_is_still_rolled_back_when_it_lands() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&expired_record()).await;
    let (app, handle) = transport(&store, &events)
        .auto_reinitialize_sessions(true)
        .store_timeout(BOUND)
        .into_router_with_handle();

    store.create.arm();
    assert_unavailable_at_the_bound(&app, "POST").await;
    assert_eq!(
        handle.store.busy_operations(),
        1,
        "the create kept the lock"
    );
    assert_unavailable_at_the_bound(&app, "POST").await;
    assert_eq!(store.inner.len().await, 1, "the create has not landed yet");
    store.create.open();

    operations_settle(&handle).await;
    assert_eq!(store.inner.len().await, 1, "the redirected record remains");
    assert_eq!(handle.session_count().await, 0);
    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::NOT_FOUND);
}

/// F3: a refresh `save` that outlasts the store timeout is not dropped, and
/// it keeps the ID locked. A DELETE cannot run ahead of it, so the save
/// cannot land after the DELETE and put the record back.
#[tokio::test(start_paused = true)]
async fn a_save_that_times_out_cannot_land_after_a_delete() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&live_record()).await;
    let (app, handle) = transport(&store, &events)
        .store_timeout(BOUND)
        .into_router_with_handle();
    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::OK);

    store.save.arm();
    assert_unavailable_at_the_bound(&app, "POST").await;
    assert_eq!(handle.store.busy_operations(), 1, "the save kept the lock");
    assert_unavailable_at_the_bound(&app, "DELETE").await;
    assert_eq!(handle.session_count().await, 1, "the DELETE did not run");
    assert!(store.stored(SESSION_ID).await.is_some());
    store.save.open();

    operations_settle(&handle).await;
    assert_eq!(send(&app, "DELETE", SESSION_ID).await, StatusCode::OK);
    assert_deleted(&app, &handle, &store).await;
}

/// F2: a record `delete` that never resolves holds the ID, but nothing else.
/// The DELETE and every later request for the ID are answered 503 within the
/// store timeout: not 404, and the session is not restored from the record
/// that is still there. Once the delete settles the ID answers 404.
#[tokio::test(start_paused = true)]
async fn a_delete_that_never_resolves_makes_the_id_unavailable_not_restorable() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&live_record()).await;
    let (app, handle) = transport(&store, &events)
        .store_timeout(BOUND)
        .into_router_with_handle();
    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::OK);

    store.delete.arm();
    assert_unavailable_at_the_bound(&app, "DELETE").await;
    assert_eq!(handle.session_count().await, 0, "the live session ended");
    assert!(store.stored(SESSION_ID).await.is_some(), "delete is parked");
    for method in ["POST", "GET", "DELETE"] {
        assert_unavailable_at_the_bound(&app, method).await;
        assert_eq!(handle.session_count().await, 0, "{method} restored it");
    }
    assert!(!handle.terminate_session(SESSION_ID).await);
    store.delete.open();

    operations_settle(&handle).await;
    assert_deleted(&app, &handle, &store).await;
}

/// The 503 carries `Retry-After` and a JSON-RPC error with the request's ID.
#[tokio::test(start_paused = true)]
async fn an_unavailable_session_is_answered_with_a_retryable_error() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&live_record()).await;
    let app = transport(&store, &events)
        .store_timeout(BOUND)
        .into_router();

    events.replay.arm();
    let response = respond(&app, "POST", SESSION_ID).await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()[header::RETRY_AFTER], "1");
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["id"], 1, "{json}");
    assert_eq!(json["error"]["code"], -32603, "{json}");
}

/// F2: the idle sweep does not wait on a removal that never resolves. It is
/// bounded, later sweeps do not revisit the stuck ID, and other sessions are
/// removed meanwhile. Session idle time is measured on the real clock, so
/// this test does not pause it.
#[tokio::test]
async fn idle_cleanup_is_not_stalled_by_a_delete_that_never_resolves() {
    let ttl = Duration::from_millis(50);
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&record_for("first")).await;
    store.seed(&record_for("second")).await;
    let (app, handle) = transport(&store, &events)
        .session_config(SessionConfig::with_ttl(ttl).cleanup_interval(Duration::from_secs(3600)))
        .store_timeout(BOUND)
        .into_router_with_handle();
    assert_eq!(send(&app, "POST", "first").await, StatusCode::OK);
    assert_eq!(send(&app, "POST", "second").await, StatusCode::OK);

    store.delete.arm();
    tokio::time::sleep(ttl * 3).await;
    let sweep = tokio::time::timeout(SETTLE_BOUND, handle.store.cleanup_expired());
    assert_eq!(sweep.await.expect("the sweep must be bounded"), 2);
    assert_eq!(handle.session_count().await, 0);
    assert_eq!(store.inner.len().await, 1, "only the parked delete is left");
    assert_eq!(handle.store.busy_operations(), 1);

    let sweep = tokio::time::timeout(BOUND / 2, handle.store.cleanup_expired());
    assert_eq!(sweep.await.expect("nothing left to wait for"), 0);
    store.delete.open();
    operations_settle(&handle).await;
    assert_eq!(store.inner.len().await, 0);
}

/// F6: a `replay_after` that outlasts the store timeout fails the restore.
/// No session is published with a counter that restarts below the buffered
/// IDs, the record stays, and the lock is free, so a retry restores the
/// session with the counter continuing after the last buffered event.
#[tokio::test(start_paused = true)]
async fn a_stuck_replay_fails_the_restore_and_publishes_nothing() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&live_record()).await;
    events
        .inner
        .append(SESSION_ID, EventRecord::new(41, "earlier"))
        .await
        .unwrap();
    let (app, handle) = transport(&store, &events)
        .store_timeout(BOUND)
        .into_router_with_handle();

    events.replay.arm();
    assert_unavailable_at_the_bound(&app, "POST").await;
    assert_eq!(handle.session_count().await, 0, "a session was published");
    assert!(
        store.stored(SESSION_ID).await.is_some(),
        "the record is gone"
    );
    assert_eq!(handle.store.busy_operations(), 0);

    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::OK);
    let session = handle.store.sessions.read().await[SESSION_ID].clone();
    assert_eq!(session.next_event_id(), 42);
}

/// F6: the same for a `replay_after` that fails.
#[tokio::test]
async fn a_failed_replay_fails_the_restore_and_publishes_nothing() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&live_record()).await;
    events
        .inner
        .append(SESSION_ID, EventRecord::new(41, "earlier"))
        .await
        .unwrap();
    let (app, handle) = transport(&store, &events).into_router_with_handle();

    events.fail_next_replay.store(true, Ordering::SeqCst);
    assert_eq!(
        send(&app, "POST", SESSION_ID).await,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(handle.session_count().await, 0, "a session was published");
    assert!(
        store.stored(SESSION_ID).await.is_some(),
        "the record is gone"
    );
    assert_eq!(handle.store.busy_operations(), 0);

    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::OK);
    let session = handle.store.sessions.read().await[SESSION_ID].clone();
    assert_eq!(session.next_event_id(), 42);
}

/// A `purge_session` that never resolves is not dropped either. The DELETE
/// is answered 503 at the store timeout with the record already gone, and
/// the ID stays locked, so nothing can reuse the event log until it is
/// purged.
#[tokio::test(start_paused = true)]
async fn a_purge_that_never_resolves_keeps_the_id_locked() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&live_record()).await;
    let (app, handle) = transport(&store, &events)
        .auto_reinitialize_sessions(true)
        .store_timeout(BOUND)
        .into_router_with_handle();
    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::OK);

    events.purge.arm();
    assert_unavailable_at_the_bound(&app, "DELETE").await;
    assert!(
        store.stored(SESSION_ID).await.is_none(),
        "record not deleted"
    );
    assert_unavailable_at_the_bound(&app, "POST").await;
    assert_eq!(handle.session_count().await, 0, "the ID was reused");
    events.purge.open();

    operations_settle(&handle).await;
    assert_eq!(store.inner.len().await, 0);
    assert_eq!(handle.session_count().await, 0);
}
