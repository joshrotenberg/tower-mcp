//! Restore, auto-reinitialization and removal of one session ID exclude each
//! other, and none of them can be left half done (#1773).
//!
//! The stores here park one call until the test lets it go, which holds a
//! restore or a removal at a chosen point while the other one is attempted.
//! Tests that only need ordering run on a paused clock: a 1 ms sleep then
//! returns once every task is idle, so "still waiting" is exact.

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
}

impl TestEventStore {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: MemoryEventStore::new(),
            replay: Gate::new(),
            purge: Gate::new(),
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
        self.inner.replay_after(session_id, after_id).await
    }

    async fn purge_session(&self, session_id: &str) -> crate::event_store::Result<()> {
        self.purge.pass().await;
        self.inner.purge_session(session_id).await
    }
}

fn live_record() -> SessionRecord {
    SessionRecord::new(SESSION_ID, "2025-11-25", Duration::from_secs(3600))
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
        builder.body(Body::empty())
    }
    .unwrap();
    app.clone().oneshot(request).await.unwrap().status()
}

/// As [`send`], failing the test if the request is still waiting on a stuck
/// event store after [`SETTLE_BOUND`].
async fn send_bounded(app: &Router, method: &str) -> StatusCode {
    tokio::time::timeout(SETTLE_BOUND, send(app, method, SESSION_ID))
        .await
        .expect("a stuck event store must not hold the request")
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
    assert_eq!(delete.await.unwrap(), StatusCode::OK);
    assert_deleted(&app, &handle, &store).await;
}

/// A store that still holds an expired record gives the auto-reinitialized
/// record another ID. The session is recovered under the ID the client sent
/// anyway, and nothing is left under the other ID.
#[tokio::test]
async fn auto_reinit_recovers_an_id_held_by_an_expired_record() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&expired_record()).await;
    let (app, handle) = transport(&store, &events)
        .auto_reinitialize_sessions(true)
        .into_router_with_handle();

    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::OK);
    assert_eq!(handle.session_count().await, 1);
    let record = store
        .stored(SESSION_ID)
        .await
        .expect("the expired record must be replaced by a current one");
    assert_eq!(
        record.client_info.map(|client| client.name).as_deref(),
        Some("auto-recovered")
    );
    assert_eq!(store.inner.len().await, 1, "a reassigned record was left");

    // The ID stays usable: again here, and from the record on an instance
    // that does not auto-reinitialize.
    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::OK);
    let other = transport(&store, &events).into_router();
    assert_eq!(send(&other, "POST", SESSION_ID).await, StatusCode::OK);
}

/// The ID can also be taken because another instance created the session
/// after this one looked. That record is restored as it is, not replaced.
#[tokio::test]
async fn auto_reinit_restores_a_record_created_since_the_lookup() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&live_record()).await;
    let (app, handle) = transport(&store, &events)
        .auto_reinitialize_sessions(true)
        .into_router_with_handle();

    store.hide_next_load.store(true, Ordering::SeqCst);
    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::OK);
    assert_eq!(handle.session_count().await, 1);
    let record = store.stored(SESSION_ID).await.unwrap();
    assert!(record.client_info.is_none(), "the record was overwritten");
    assert_eq!(store.inner.len().await, 1, "a reassigned record was left");
}

/// As above, when that record belongs to someone else: the caller gets
/// nothing, and the record is untouched.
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
    assert!(registry.get(SESSION_ID, &bob).await.is_none());
    assert!(registry.sessions.read().await.is_empty());
    assert_eq!(registry.busy_operations(), 0);
    let stored = store.stored(SESSION_ID).await.unwrap();
    assert_eq!(stored.principal.as_deref(), Some("alice"));
    assert_eq!(store.inner.len().await, 1, "a reassigned record was left");
}

/// The caller disconnects while the record the store redirected to another ID
/// is being rolled back. The rollback still finishes: the redirected record
/// is gone, the record under the requested ID is complete, and the ID's lock
/// is free for the next request.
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
    let record = store
        .stored(SESSION_ID)
        .await
        .expect("the requested ID must hold a current record");
    assert_eq!(
        record.client_info.map(|client| client.name).as_deref(),
        Some("auto-recovered")
    );
    assert_eq!(handle.session_count().await, 0, "nobody was left to use it");
    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::OK);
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

/// An event store that never answers `replay_after` holds the restore, and
/// the ID's lock, only for the configured bound. The session is then restored
/// with a fresh event counter, and can still be deleted.
#[tokio::test(start_paused = true)]
async fn restore_gives_up_on_a_stuck_replay_after_the_bound() {
    let bound = Duration::from_millis(50);
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&live_record()).await;
    events
        .inner
        .append(SESSION_ID, EventRecord::new(41, "earlier"))
        .await
        .unwrap();
    let (app, handle) = transport(&store, &events)
        .event_store_timeout(bound)
        .into_router_with_handle();

    events.replay.arm();
    let started = tokio::time::Instant::now();
    assert_eq!(send_bounded(&app, "POST").await, StatusCode::OK);
    assert_eq!(started.elapsed(), bound);
    assert_eq!(handle.store.busy_operations(), 0);
    let session = handle.store.sessions.read().await[SESSION_ID].clone();
    assert_eq!(session.next_event_id(), 1, "the counter was not seeded");

    assert_eq!(send(&app, "DELETE", SESSION_ID).await, StatusCode::OK);
    assert_deleted(&app, &handle, &store).await;
}

/// An event store that never answers `purge_session` holds a removal only for
/// the configured bound. The DELETE still succeeds, because the session and
/// its record were gone before the purge started.
#[tokio::test(start_paused = true)]
async fn removal_gives_up_on_a_stuck_purge_after_the_bound() {
    let bound = Duration::from_millis(50);
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&live_record()).await;
    let (app, handle) = transport(&store, &events)
        .event_store_timeout(bound)
        .into_router_with_handle();
    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::OK);

    events.purge.arm();
    let started = tokio::time::Instant::now();
    assert_eq!(send_bounded(&app, "DELETE").await, StatusCode::OK);
    assert_eq!(started.elapsed(), bound);
    assert_deleted(&app, &handle, &store).await;
}

/// Idle expiry goes through the same bounded purge. Session idle time is
/// measured on the real clock, so this one does not pause it.
#[tokio::test]
async fn idle_cleanup_gives_up_on_a_stuck_purge_after_the_bound() {
    let ttl = Duration::from_millis(50);
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&live_record()).await;
    let (app, handle) = transport(&store, &events)
        .session_config(SessionConfig::with_ttl(ttl).cleanup_interval(Duration::from_secs(3600)))
        .event_store_timeout(Duration::from_millis(50))
        .into_router_with_handle();
    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::OK);

    events.purge.arm();
    tokio::time::sleep(ttl * 3).await;
    let cleanup = tokio::time::timeout(SETTLE_BOUND, handle.store.cleanup_expired());
    assert_eq!(
        cleanup.await.expect("cleanup must not wait for the purge"),
        1
    );
    assert_eq!(handle.session_count().await, 0);
    assert_eq!(handle.store.busy_operations(), 0);
}
