//! Lookup, restore, record writes and removal of one session ID exclude each
//! other, and an admitted removal runs to its end (#1773).
//!
//! The stores here park one call until the test lets it go, which holds an
//! operation at a chosen point while another one is attempted. Most tests run
//! on a paused clock: a 1 ms sleep then returns once every task is idle, so
//! "still waiting" is exact.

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

    /// Wait until a call is parked here. Bounded, so that a call that never
    /// comes fails the test instead of hanging it.
    async fn reached(&self) {
        tokio::time::timeout(SETTLE_BOUND, Self::take(&self.started))
            .await
            .expect("the gated call was never made");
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
    /// Parks `create` after it wrote, as a layered store does while it
    /// mirrors the committed record into its cache.
    create_committed: Gate,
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
            create_committed: Gate::new(),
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
        let created = self.inner.create(record).await;
        self.create_committed.pass().await;
        created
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
}

impl TestEventStore {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: MemoryEventStore::new(),
            replay: Gate::new(),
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
        self.inner.purge_session(session_id).await
    }
}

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

fn spawn_send(app: &Router, method: &'static str) -> tokio::task::JoinHandle<StatusCode> {
    spawn_send_to(app, method, SESSION_ID)
}

fn spawn_send_to(
    app: &Router,
    method: &'static str,
    id: &str,
) -> tokio::task::JoinHandle<StatusCode> {
    let (app, id) = (app.clone(), id.to_owned());
    tokio::spawn(async move { send(&app, method, &id).await })
}

/// Let every task run as far as it can. Only exact on a paused clock, which
/// moves once all of them are idle.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(1)).await;
}

async fn initialize(app: &Router) -> Response {
    let request = Request::builder()
        .method("POST")
        .uri("/")
        .header("Content-Type", "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .body(Body::from(
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-11-25",
                    "capabilities": {},
                    "clientInfo": { "name": "test", "version": "1.0" }
                }
            })
            .to_string(),
        ))
        .unwrap();
    app.clone().oneshot(request).await.unwrap()
}

/// Wait until `users` futures hold or wait for the guard of `id`: with the
/// holder known, that is the moment a request has queued behind it. Yields
/// instead of sleeping, so nothing is inferred from elapsed time.
async fn guard_users_reach(handle: &SessionHandle, id: &str, users: usize) {
    tokio::time::timeout(SETTLE_BOUND, async {
        while handle.store.guard_users(id) != users {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "expected {users} users of the guard, found {}",
            handle.store.guard_users(id)
        )
    });
}

/// A TTL under which a session is expired as soon as it is idle, so that a
/// test of idle cleanup needs no sleep. (Idle time is measured on the real
/// clock, which a paused Tokio clock does not move.)
fn expire_at_once() -> SessionConfig {
    SessionConfig::with_ttl(Duration::ZERO)
        .max_sessions(1)
        .cleanup_interval(Duration::from_secs(3600))
}

/// Wait until no session ID has a guard registered.
async fn operations_settle(handle: &SessionHandle) {
    tokio::time::timeout(SETTLE_BOUND, async {
        while handle.store.guard_entries() > 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("every session operation must finish and release its guard");
}

/// The session is gone for good: nothing live, nothing stored, no guard held,
/// and its ID answers 404.
async fn assert_deleted(app: &Router, handle: &SessionHandle, store: &TestSessionStore) {
    assert_eq!(send(app, "POST", SESSION_ID).await, StatusCode::NOT_FOUND);
    assert!(store.stored(SESSION_ID).await.is_none(), "record came back");
    assert_eq!(store.inner.len().await, 0);
    assert_eq!(handle.session_count().await, 0);
    assert_eq!(handle.store.guard_entries(), 0);
}

/// #1773, the window the issue describes, and the test it asks for. A restore
/// is parked in `replay_after` when the DELETE arrives. The DELETE waits for
/// the restore, then removes what it restored, so the restore cannot write
/// the record back afterwards.
#[tokio::test(start_paused = true)]
async fn delete_during_a_restore_parked_in_replay_leaves_no_session() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&live_record()).await;
    let (app, handle) = transport(&store, &events).into_router_with_handle();

    events.replay.arm();
    let restore = spawn_send(&app, "POST");
    events.replay.reached().await;

    let delete = spawn_send(&app, "DELETE");
    settle().await;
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
    settle().await;
    assert!(
        !delete.is_finished(),
        "DELETE must not complete between the record load and the live insert"
    );
    store.load.open();

    assert_eq!(restore.await.unwrap(), StatusCode::OK);
    assert_eq!(delete.await.unwrap(), StatusCode::OK);
    assert_deleted(&app, &handle, &store).await;
}

/// A DELETE cannot run ahead of the record refresh of a live lookup, so the
/// refresh cannot write the record back after the DELETE deleted it.
#[tokio::test(start_paused = true)]
async fn delete_waits_for_the_record_refresh_of_a_live_lookup() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&live_record()).await;
    let (app, handle) = transport(&store, &events).into_router_with_handle();
    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::OK);

    store.save.arm();
    let lookup = spawn_send(&app, "POST");
    store.save.reached().await;

    let delete = spawn_send(&app, "DELETE");
    settle().await;
    assert!(
        !delete.is_finished(),
        "DELETE must not complete while a refresh of the record is in flight"
    );
    store.save.open();

    assert_eq!(lookup.await.unwrap(), StatusCode::OK);
    assert_eq!(delete.await.unwrap(), StatusCode::OK);
    assert_deleted(&app, &handle, &store).await;
}

/// The same for the record save at the end of `initialize`, which can land
/// late: a DELETE of the new session waits for it.
#[tokio::test(start_paused = true)]
async fn delete_waits_for_a_late_initialize_save() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    let (app, handle) = transport(&store, &events).into_router_with_handle();

    store.save.arm();
    let init = tokio::spawn({
        let app = app.clone();
        async move { initialize(&app).await.status() }
    });
    store.save.reached().await;
    let id = handle.list_sessions().await[0].id.clone();

    let delete = spawn_send_to(&app, "DELETE", &id);
    settle().await;
    assert!(
        !delete.is_finished(),
        "DELETE must not complete while the initialize save is in flight"
    );
    store.save.open();

    assert_eq!(init.await.unwrap(), StatusCode::OK);
    assert_eq!(delete.await.unwrap(), StatusCode::OK);
    assert_eq!(send(&app, "POST", &id).await, StatusCode::NOT_FOUND);
    assert!(store.stored(&id).await.is_none(), "record came back");
    assert_eq!(handle.session_count().await, 0);
    assert_eq!(handle.store.guard_entries(), 0);
}

/// `terminate_session` runs to the end of the record delete with the ID
/// guarded. A reconnect that arrives while the delete is in flight waits
/// behind it and finds nothing to restore.
#[tokio::test(start_paused = true)]
async fn terminate_session_with_a_reconnect_queued_removes_the_session() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&live_record()).await;
    let (app, handle) = transport(&store, &events).into_router_with_handle();
    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::OK);

    store.delete.arm();
    let terminate = tokio::spawn({
        let handle = handle.clone();
        async move { handle.terminate_session(SESSION_ID).await }
    });
    store.delete.reached().await;
    assert_eq!(handle.session_count().await, 0, "evicted before the delete");

    let reconnect = spawn_send(&app, "POST");
    settle().await;
    assert!(
        !reconnect.is_finished(),
        "a request must wait for the removal of its session"
    );
    assert!(
        !terminate.is_finished(),
        "reported before the record is gone"
    );
    store.delete.open();

    assert!(terminate.await.unwrap());
    assert_eq!(reconnect.await.unwrap(), StatusCode::NOT_FOUND);
    assert_deleted(&app, &handle, &store).await;
}

/// Idle cleanup takes an expired session out of the live map at once, which
/// frees its place under `max_sessions`, and does not wait for a slow record
/// delete. A reconnect that arrives meanwhile queues behind the delete and
/// gets 404.
#[tokio::test]
async fn idle_cleanup_with_a_reconnect_queued_deletes_the_record_and_frees_the_slot() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&live_record()).await;
    let (app, handle) = transport(&store, &events)
        .session_config(expire_at_once())
        .into_router_with_handle();
    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::OK);

    store.delete.arm();
    let sweep = tokio::time::timeout(SETTLE_BOUND, handle.store.cleanup_expired());
    assert_eq!(
        sweep.await.expect("the sweep must not wait for the delete"),
        1
    );
    assert_eq!(handle.session_count().await, 0);
    store.delete.reached().await;
    assert_eq!(handle.store.guard_users(SESSION_ID), 1, "the removal");

    let reconnect = spawn_send(&app, "POST");
    guard_users_reach(&handle, SESSION_ID, 2).await;
    assert_eq!(
        initialize(&app).await.status(),
        StatusCode::OK,
        "the expired session still holds the only slot"
    );
    assert!(!reconnect.is_finished(), "answered before the delete ran");
    store.delete.open();

    assert_eq!(reconnect.await.unwrap(), StatusCode::NOT_FOUND);
    operations_settle(&handle).await;
    assert_eq!(store.inner.len().await, 1, "only the new session's record");
}

/// An expired session whose guard is busy is evicted all the same. Its ID is
/// fenced: a reconnect that was already waiting for the guard, and one that
/// arrives later, are answered 503 instead of restoring the session from the
/// record that is about to be deleted. The slot is free meanwhile, and once
/// the deletion has run the ID answers 404.
#[tokio::test]
async fn busy_eviction_frees_the_slot_and_fences_the_id_until_its_record_is_deleted() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&live_record()).await;
    let (app, handle) = transport(&store, &events)
        .session_config(expire_at_once())
        .into_router_with_handle();
    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::OK);

    // A lookup parks in its record refresh, holding the guard, and a
    // reconnect queues behind it.
    store.save.arm();
    let parked = spawn_send(&app, "POST");
    store.save.reached().await;
    let queued = spawn_send(&app, "POST");
    guard_users_reach(&handle, SESSION_ID, 2).await;

    let sweep = tokio::time::timeout(SETTLE_BOUND, handle.store.cleanup_expired());
    assert_eq!(
        sweep.await.expect("the sweep must not wait for the guard"),
        1
    );
    assert_eq!(handle.session_count().await, 0);
    assert_eq!(
        handle.store.guard_users(SESSION_ID),
        3,
        "the lookup, the reconnect, and the deletion queued last"
    );
    assert_eq!(
        initialize(&app).await.status(),
        StatusCode::OK,
        "the expired session still holds the only slot"
    );
    assert_eq!(
        send(&app, "POST", SESSION_ID).await,
        StatusCode::SERVICE_UNAVAILABLE,
        "the fenced ID must be unavailable, not restored and not gone"
    );
    assert_eq!(store.inner.len().await, 2, "old record and the new one");
    assert!(!queued.is_finished());
    store.save.open();

    // The lookup that was already admitted finishes with its session.
    assert_eq!(parked.await.unwrap(), StatusCode::OK);
    assert_eq!(
        queued.await.unwrap(),
        StatusCode::SERVICE_UNAVAILABLE,
        "the queued reconnect got the guard before the deletion"
    );
    operations_settle(&handle).await;
    assert_eq!(store.inner.len().await, 1, "the old record is still there");
    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::NOT_FOUND);
    assert_eq!(handle.session_count().await, 1, "the new session only");
}

/// The fence and the live map are read as one. A lookup that already holds
/// the guard, and has not read the live map yet, is the busy operation when
/// the sweep evicts its expired session. It must see the fence, not a miss:
/// on a miss it would restore the session from a record that is still valid
/// (another instance may have refreshed it), and the deletion queued behind
/// it would then delete the record under a live session.
#[tokio::test]
async fn a_lookup_holding_the_guard_cannot_restore_a_session_evicted_under_it() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&live_record()).await;
    let (app, handle) = transport(&store, &events)
        .session_config(expire_at_once())
        .into_router_with_handle();
    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::OK);

    // Park a lookup after it took the guard and before it reads the live map.
    handle.store.before_live_lookup.arm();
    let lookup = spawn_send(&app, "POST");
    handle.store.before_live_lookup.reached().await;

    assert_eq!(handle.store.cleanup_expired().await, 1, "busy eviction");
    assert_eq!(handle.session_count().await, 0);
    assert_eq!(
        handle.store.guard_users(SESSION_ID),
        2,
        "the lookup, and the deletion queued behind it"
    );
    // The record is valid when the lookup resumes.
    store.seed(&live_record()).await;
    handle.store.before_live_lookup.resume();

    assert_eq!(
        lookup.await.unwrap(),
        StatusCode::SERVICE_UNAVAILABLE,
        "the lookup must honor the fence set while it held the guard"
    );
    operations_settle(&handle).await;
    assert_eq!(handle.session_count().await, 0, "the session was restored");
    assert_eq!(store.inner.len().await, 0, "the record was not deleted");
    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::NOT_FOUND);
}

/// A request that finds the guard of its ID held waits for
/// [`SESSION_GUARD_WAIT`] and is then answered 503 with `Retry-After` and a
/// JSON-RPC error carrying its own ID. Nothing is restored on its behalf.
#[tokio::test(start_paused = true)]
async fn a_waiter_on_a_held_guard_gets_503_at_the_bound_and_restores_nothing() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&live_record()).await;
    let (app, handle) = transport(&store, &events).into_router_with_handle();

    store.load.arm();
    let holder = spawn_send(&app, "POST");
    store.load.reached().await;

    let started = tokio::time::Instant::now();
    let response = respond(&app, "POST", SESSION_ID).await;
    assert_eq!(
        (response.status(), started.elapsed()),
        (StatusCode::SERVICE_UNAVAILABLE, SESSION_GUARD_WAIT)
    );
    assert_eq!(response.headers()[header::RETRY_AFTER], "1");
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["id"], 1, "{json}");
    assert_eq!(json["error"]["code"], -32603, "{json}");
    assert_eq!(handle.session_count().await, 0, "the waiter restored it");
    assert_eq!(
        send(&app, "DELETE", SESSION_ID).await,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert!(store.stored(SESSION_ID).await.is_some());

    store.load.open();
    assert_eq!(holder.await.unwrap(), StatusCode::OK);
    assert_eq!(handle.store.guard_entries(), 0);
}

/// A restore whose caller disconnects stops at the store call it was waiting
/// on and lets go of the guard at once: no guard entry and no task is left
/// for the ID, and the next request is served. Before the live insert nothing
/// is live; after it the session is live with a record that was not
/// refreshed.
#[tokio::test(start_paused = true)]
async fn a_cancelled_restore_leaves_no_guard_entry() {
    for (parked_in, live_after) in [("load", 0), ("replay", 0), ("save", 1)] {
        let (store, events) = (TestSessionStore::new(), TestEventStore::new());
        store.seed(&live_record()).await;
        let (app, handle) = transport(&store, &events).into_router_with_handle();
        let gate = match parked_in {
            "load" => &store.load,
            "replay" => &events.replay,
            _ => &store.save,
        };

        gate.arm();
        let restore = spawn_send(&app, "POST");
        gate.reached().await;
        assert_eq!(handle.store.guard_entries(), 1, "{parked_in}");
        restore.abort();
        assert!(restore.await.unwrap_err().is_cancelled());

        assert_eq!(handle.store.guard_entries(), 0, "{parked_in}");
        assert_eq!(handle.session_count().await, live_after, "{parked_in}");
        assert_eq!(
            send(&app, "POST", SESSION_ID).await,
            StatusCode::OK,
            "{parked_in}"
        );
        assert_eq!(handle.session_count().await, 1, "{parked_in}");
    }
}

/// An ID whose record has expired but is still in the store is not taken
/// over. The client is told to initialize a new session, the record the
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
    assert_eq!(handle.store.guard_entries(), 0);
    assert_eq!(store.inner.len().await, 1, "a reassigned record was left");
    assert!(
        store.stored(SESSION_ID).await.is_none(),
        "the expired record was replaced by a current one"
    );
    assert_eq!(events.inner.total_events().await, 1);
}

/// The ID can also be taken because another instance created the session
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

/// As above, when that record belongs to someone else. The caller gets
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
    assert_eq!(registry.guard_entries(), 0);
    let stored = store.stored(SESSION_ID).await.unwrap();
    assert_eq!(stored.principal.as_deref(), Some("alice"));
    assert_eq!(store.inner.len().await, 1, "a reassigned record was left");
}

/// The caller disconnects while the record the store redirected to another ID
/// is being rolled back. The rollback still finishes, with the guard held
/// until it has: the redirected record is gone, nothing else changed, and the
/// next request for the ID is answered.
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
        handle.store.guard_entries(),
        1,
        "the rollback keeps the guard after its caller is gone"
    );
    store.delete.open();

    operations_settle(&handle).await;
    assert_eq!(store.inner.len().await, 1, "the redirected record remains");
    assert!(store.stored(SESSION_ID).await.is_none());
    assert_eq!(handle.session_count().await, 0);
    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::NOT_FOUND);
}

/// The caller disconnects after the store committed the record under another
/// ID but before `create` returned, which a layered store allows while it
/// mirrors the record into its cache. The claim is one piece of work with
/// its rollback, so the redirected record is still deleted.
#[tokio::test]
async fn a_claim_cancelled_after_the_reassignment_commits_is_rolled_back() {
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&expired_record()).await;
    let (app, handle) = transport(&store, &events)
        .auto_reinitialize_sessions(true)
        .into_router_with_handle();

    store.create_committed.arm();
    let request = spawn_send(&app, "POST");
    store.create_committed.reached().await;
    assert_eq!(store.inner.len().await, 2, "the reassignment committed");
    request.abort();
    assert!(request.await.unwrap_err().is_cancelled());
    store.create_committed.open();

    operations_settle(&handle).await;
    assert_eq!(store.inner.len().await, 1, "the redirected record remains");
    assert_eq!(handle.session_count().await, 0);
    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::NOT_FOUND);
}

/// Work that can outlive its caller is admitted only while a background slot
/// is free. With none, a DELETE and an auto-reinitialization are answered
/// 503 before anything is changed, and the sweep leaves expired sessions for
/// its next run.
#[tokio::test]
async fn nothing_is_admitted_without_a_background_slot() {
    let ttl = Duration::from_millis(50);
    let (store, events) = (TestSessionStore::new(), TestEventStore::new());
    store.seed(&live_record()).await;
    let (app, handle) = transport(&store, &events)
        .session_config(SessionConfig::with_ttl(ttl).cleanup_interval(Duration::from_secs(3600)))
        .auto_reinitialize_sessions(true)
        .into_router_with_handle();
    assert_eq!(send(&app, "POST", SESSION_ID).await, StatusCode::OK);
    tokio::time::sleep(ttl * 3).await;

    let slots = handle.store.exhaust_background();
    assert_eq!(handle.store.cleanup_expired().await, 0);
    assert_eq!(
        send(&app, "DELETE", SESSION_ID).await,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        send(&app, "POST", "unknown-id").await,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(handle.session_count().await, 1, "something was removed");
    assert_eq!(store.inner.len().await, 1, "something was written");
    assert_eq!(handle.store.guard_entries(), 0);

    drop(slots);
    assert_eq!(handle.store.cleanup_expired().await, 1);
    assert_eq!(handle.session_count().await, 0);
    assert_eq!(store.inner.len().await, 0);
}
