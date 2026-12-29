//! Session management for [`HttpTransport`](super::HttpTransport).
//!
//! The live [`Session`] runtime state, its [`SessionRegistry`], the public
//! [`SessionConfig`], and the [`SessionHandle`] / [`SessionInfo`] pair used to
//! inspect and manage sessions from outside the transport.
//!
//! Split out of `http.rs` in #1256 (phase 3). An `impl` block in a child
//! module, so none of these types' paths changed -- `http.rs` re-exports the
//! public ones (`SessionConfig`, `SessionInfo`, `SessionHandle`,
//! `DEFAULT_SESSION_TTL`) at their existing locations.

use super::*;
use tokio_util::sync::DropGuard;

/// Session state for HTTP transport
/// How a session produces its MCP service for request processing.
pub(super) enum SessionServiceSource {
    /// Session was created from an McpRouter with a factory for middleware wrapping.
    Router {
        router: McpRouter,
        factory: ServiceFactory,
    },
    /// Session was created from a pre-built boxed service (e.g., McpProxy).
    /// Wrapped in Mutex because BoxCloneService is Send but not Sync,
    /// and Session must be Sync for Arc<Session> to be Send.
    Boxed(std::sync::Mutex<McpBoxService>),
}

pub(super) struct Session {
    /// Session ID
    pub(super) id: String,
    /// The principal that created this session (#1515). `None` is an
    /// anonymous session, which only anonymous requests match.
    ///
    /// Fixed for the life of the session: set when the session is created or
    /// restored, and persisted in the [`SessionRecord`](crate::session_store::SessionRecord).
    pub(super) principal: Option<String>,
    /// Source for creating the MCP service
    pub(super) service_source: SessionServiceSource,
    /// Broadcast channel for SSE notifications and outgoing requests
    pub(super) notifications_tx: broadcast::Sender<String>,
    /// When this session was created
    created_at: Instant,
    /// Last time this session was accessed: a request lookup, or the end of
    /// its last active exchange. A `std` mutex so an [`ExchangeGuard`] can
    /// refresh it on drop; it is never held across an await.
    last_accessed: std::sync::Mutex<Instant>,
    /// In-flight request POSTs on this session. While any is open, idle
    /// cleanup leaves the session alone. See [`Session::begin_exchange`].
    active_exchanges: std::sync::atomic::AtomicUsize,
    /// Pending outgoing requests waiting for responses
    pending_requests: PendingClientRequests,
    /// Cancelled once the session has left the live map (DELETE, expiry, or
    /// an aborted initialize) and its stored record is deleted, so
    /// request-scoped POST streams that are still waiting on the client end
    /// and release their pending requests, and an open GET notification
    /// stream ends (#1754). See [`Session::terminate_on_drop`]. Also
    /// cancelled when the session is dropped, so the notification forwarder
    /// always ends with it (#1772).
    pub(super) terminated: CancellationToken,
    /// Session-wide allocator for request-scoped server-to-client request IDs.
    ///
    /// Each originating POST owns a separate channel, but IDs must remain
    /// unique across concurrent POSTs in the same session.
    pub(super) request_id_allocator: Option<Arc<AtomicI64>>,
    /// Negotiated protocol version (set after initialize)
    pub(super) protocol_version: RwLock<String>,
    /// Client implementation info advertised in the `initialize` request.
    ///
    /// Populated by `handle_post` after a successful initialize response,
    /// and restored from a [`SessionRecord`](crate::session_store::SessionRecord)
    /// when a session is rebuilt from the persistent store. `None` until the
    /// first initialize completes.
    pub(super) client_info: RwLock<Option<Implementation>>,
    /// Client capabilities advertised in the `initialize` request.
    ///
    /// Populated by `handle_post` after a successful initialize response,
    /// and restored from a [`SessionRecord`](crate::session_store::SessionRecord)
    /// when a session is rebuilt from the persistent store. `None` until the
    /// first initialize completes.
    pub(super) client_capabilities: RwLock<Option<ClientCapabilities>>,
    /// Counter for SSE event IDs (for stream resumption per SEP-1699)
    event_counter: AtomicU64,
    /// Pluggable store for SSE events (enables cross-instance replay)
    event_store: Arc<dyn crate::event_store::EventStore>,
    /// Whether `notifications/initialized` has been received from the client.
    ///
    /// Per the MCP 2025-11-25 spec, clients MUST send this notification after
    /// receiving the `initialize` response and before sending any other requests.
    /// Checked by `handle_post` when `strict_initialization` is enabled on
    /// [`SessionConfig`]. Pre-initialized sessions (optional_sessions path) and
    /// restored sessions start with this set to `true`.
    pub(super) initialized_notification_received: std::sync::atomic::AtomicBool,
}

impl Session {
    pub(super) fn new(
        router: McpRouter,
        sampling_enabled: bool,
        service_factory: ServiceFactory,
        event_store: Arc<dyn crate::event_store::EventStore>,
    ) -> Self {
        let (notifications_tx, _) = broadcast::channel(100);

        // Set up notification forwarding: mpsc -> broadcast
        // The router sends notifications (progress, log, resource updates) to
        // an mpsc channel. We bridge these to the session's broadcast channel
        // so they reach connected SSE clients.
        let (notif_sender, notif_receiver) = notification_channel(256);
        let router = router.with_notification_sender(notif_sender);
        let terminated = CancellationToken::new();
        spawn_notification_forwarder(notif_receiver, notifications_tx.clone(), terminated.clone());

        let request_id_allocator = if sampling_enabled {
            Some(Arc::new(AtomicI64::new(1)))
        } else {
            None
        };

        let now = Instant::now();
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            principal: None,
            service_source: SessionServiceSource::Router {
                router,
                factory: service_factory,
            },
            notifications_tx,
            created_at: now,
            last_accessed: std::sync::Mutex::new(now),
            active_exchanges: std::sync::atomic::AtomicUsize::new(0),
            pending_requests: PendingClientRequests::new(),
            terminated,
            request_id_allocator,
            protocol_version: RwLock::new(LATEST_PROTOCOL_VERSION.to_string()),
            client_info: RwLock::new(None),
            client_capabilities: RwLock::new(None),
            event_counter: AtomicU64::new(0),
            event_store,
            initialized_notification_received: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Create a session from a pre-built boxed service.
    ///
    /// This is used when the transport is created via [`HttpTransport::from_service()`].
    /// Notification bridging and sampling setup are skipped — the caller is
    /// responsible for configuring these on the service before passing it in.
    fn from_service(
        service: McpBoxService,
        event_store: Arc<dyn crate::event_store::EventStore>,
    ) -> Self {
        let (notifications_tx, _) = broadcast::channel(100);

        let now = Instant::now();
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            principal: None,
            service_source: SessionServiceSource::Boxed(std::sync::Mutex::new(service)),
            notifications_tx,
            created_at: now,
            last_accessed: std::sync::Mutex::new(now),
            active_exchanges: std::sync::atomic::AtomicUsize::new(0),
            pending_requests: PendingClientRequests::new(),
            terminated: CancellationToken::new(),
            request_id_allocator: None,
            protocol_version: RwLock::new(LATEST_PROTOCOL_VERSION.to_string()),
            client_info: RwLock::new(None),
            client_capabilities: RwLock::new(None),
            event_counter: AtomicU64::new(0),
            event_store,
            initialized_notification_received: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Rebuild a session from a [`SessionRecord`] so a request for an
    /// unknown session ID can be served transparently.
    ///
    /// The router is pre-marked initialized and the protocol version is
    /// restored from the record. Runtime state (broadcast channels,
    /// pending-request table, and legacy resource subscription memberships) is
    /// freshly allocated — in-flight state from before the rebuild is not
    /// recovered. Clients must resubscribe to resources after restoration. The
    /// `event_counter` is left at zero; the [`SessionRegistry`] seeds it from
    /// the event store so future event IDs don't collide with buffered ones.
    fn restored(
        record: &crate::session_store::SessionRecord,
        router: McpRouter,
        sampling_enabled: bool,
        service_factory: ServiceFactory,
        event_store: Arc<dyn crate::event_store::EventStore>,
    ) -> Self {
        // Skip the Initializing intermediate state — this session was
        // already initialized on the original instance.
        router.session().mark_preinitialized();
        // Handlers read the client's identity through `ctx.client_info()`,
        // which falls back to session state, and read its capabilities and
        // negotiated extensions from the same place. Re-insert what
        // `initialize` stored there.
        router.record_client_handshake(
            &record.protocol_version,
            record.client_capabilities.as_ref(),
            record.client_info.as_ref(),
        );

        let (notifications_tx, _) = broadcast::channel(100);
        let (notif_sender, notif_receiver) = notification_channel(256);
        let router = router.with_notification_sender(notif_sender);
        let terminated = CancellationToken::new();
        spawn_notification_forwarder(notif_receiver, notifications_tx.clone(), terminated.clone());

        let request_id_allocator = if sampling_enabled {
            Some(Arc::new(AtomicI64::new(1)))
        } else {
            None
        };

        let now = Instant::now();
        Self {
            id: record.id.clone(),
            principal: record.principal.clone(),
            service_source: SessionServiceSource::Router {
                router,
                factory: service_factory,
            },
            notifications_tx,
            created_at: now,
            last_accessed: std::sync::Mutex::new(now),
            active_exchanges: std::sync::atomic::AtomicUsize::new(0),
            pending_requests: PendingClientRequests::new(),
            terminated,
            request_id_allocator,
            protocol_version: RwLock::new(record.protocol_version.clone()),
            client_info: RwLock::new(record.client_info.clone()),
            client_capabilities: RwLock::new(record.client_capabilities.clone()),
            event_counter: AtomicU64::new(0),
            event_store,
            // Restored sessions already completed the handshake on a previous
            // instance; treat `notifications/initialized` as already received.
            initialized_notification_received: std::sync::atomic::AtomicBool::new(true),
        }
    }

    /// Rebuild a session from a [`SessionRecord`] for transports built
    /// with [`HttpTransport::from_service`]. The service's internal state
    /// (if any) is not restored — the caller is responsible for anything
    /// beyond the metadata in the record.
    fn from_service_restored(
        service: McpBoxService,
        record: &crate::session_store::SessionRecord,
        event_store: Arc<dyn crate::event_store::EventStore>,
    ) -> Self {
        let (notifications_tx, _) = broadcast::channel(100);
        let now = Instant::now();
        Self {
            id: record.id.clone(),
            principal: record.principal.clone(),
            service_source: SessionServiceSource::Boxed(std::sync::Mutex::new(service)),
            notifications_tx,
            created_at: now,
            last_accessed: std::sync::Mutex::new(now),
            active_exchanges: std::sync::atomic::AtomicUsize::new(0),
            pending_requests: PendingClientRequests::new(),
            terminated: CancellationToken::new(),
            request_id_allocator: None,
            protocol_version: RwLock::new(record.protocol_version.clone()),
            client_info: RwLock::new(record.client_info.clone()),
            client_capabilities: RwLock::new(record.client_capabilities.clone()),
            event_counter: AtomicU64::new(0),
            event_store,
            // Restored sessions already completed the handshake on a previous
            // instance; treat `notifications/initialized` as already received.
            initialized_notification_received: std::sync::atomic::AtomicBool::new(true),
        }
    }

    /// Bind this session to the principal that created it.
    fn with_principal(mut self, principal: Option<String>) -> Self {
        self.principal = principal;
        self
    }

    /// Create a middleware-wrapped service from this session's service source.
    pub(super) fn make_service(&self) -> McpBoxService {
        match &self.service_source {
            SessionServiceSource::Router { router, factory } => (factory)(router.clone()),
            SessionServiceSource::Boxed(mutex) => mutex.lock().unwrap().clone(),
        }
    }

    /// Handle a client notification (fire-and-forget, no response).
    ///
    /// For router-based sessions, delegates to the router's notification handler.
    /// For service-based sessions, notifications are logged but not processed
    /// (the service should handle its own notification needs).
    pub(super) fn handle_notification(&self, notification: McpNotification) {
        match &self.service_source {
            SessionServiceSource::Router { router, .. } => {
                router.handle_notification(notification);
            }
            SessionServiceSource::Boxed(_) => {
                tracing::debug!(
                    notification = ?notification,
                    "Notification received on service-based session (not forwarded)"
                );
            }
        }
    }

    /// Whether an externally supplied notification belongs on this session's
    /// legacy SSE stream.
    ///
    /// Router-backed resource updates honor the exact URI memberships created
    /// by `resources/subscribe`. A boxed service exposes no router state for
    /// the transport to inspect, so it retains the caller-owned broadcast
    /// behavior that [`HttpTransport::from_service`] has always provided.
    fn accepts_external_notification(&self, notification: &ServerNotification) -> bool {
        match (notification, &self.service_source) {
            (
                ServerNotification::ResourceUpdated { uri },
                SessionServiceSource::Router { router, .. },
            ) => router.is_subscribed(uri),
            _ => true,
        }
    }

    /// Get the next SSE event ID for this session.
    ///
    /// Event IDs are monotonically increasing per session, enabling
    /// stream resumption via the Last-Event-ID header (SEP-1699).
    pub(super) fn next_event_id(&self) -> u64 {
        self.event_counter.fetch_add(1, Ordering::SeqCst)
    }

    /// Buffer an event for potential replay (SEP-1699).
    ///
    /// Delegates to the configured [`EventStore`](crate::event_store::EventStore).
    /// Store errors are logged but non-fatal — the transport continues
    /// serving the client even if the external event buffer is unavailable,
    /// since the event has already been sent on the live SSE stream.
    pub(super) async fn buffer_event(&self, id: u64, data: String) {
        let record = crate::event_store::EventRecord::new(id, data);
        if let Err(e) = self.event_store.append(&self.id, record).await {
            tracing::warn!(session_id = %self.id, event_id = id, error = %e, "Failed to append event to event store");
        }
    }

    /// Get buffered events after the given event ID.
    ///
    /// Returns events with IDs greater than `after_id`, in order. Used for
    /// stream resumption when a client reconnects with the `Last-Event-ID`
    /// header. Store errors produce an empty replay list and are logged.
    pub(super) async fn get_events_after(
        &self,
        after_id: u64,
    ) -> Vec<crate::event_store::EventRecord> {
        match self.event_store.replay_after(&self.id, after_id).await {
            Ok(events) => events,
            Err(e) => {
                tracing::warn!(session_id = %self.id, error = %e, "Failed to replay events from event store");
                Vec::new()
            }
        }
    }

    /// Update the last accessed time
    async fn touch(&self) {
        self.mark_accessed();
    }

    fn mark_accessed(&self) {
        *self
            .last_accessed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Instant::now();
    }

    fn last_accessed(&self) -> Instant {
        *self
            .last_accessed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Check if the session has expired: idle for longer than `ttl`, with
    /// no exchange still open (#1724).
    async fn is_expired(&self, ttl: Duration) -> bool {
        self.active_exchanges.load(Ordering::Acquire) == 0 && self.last_accessed().elapsed() > ttl
    }

    /// Mark a request POST active until the returned guard drops.
    ///
    /// A long call can still send notifications on GET or client requests
    /// on its associated POST stream. Neither stream should expire during
    /// the call. Dropping the last guard restarts the idle clock, so the
    /// TTL counts from the end of the work. Explicit DELETE,
    /// `terminate_session`, and server shutdown are unaffected.
    pub(super) fn begin_exchange(self: &Arc<Self>) -> ExchangeGuard {
        self.active_exchanges.fetch_add(1, Ordering::AcqRel);
        ExchangeGuard {
            session: self.clone(),
        }
    }

    /// Store a pending request.
    ///
    /// Returns `false` if the waiter already gave up, in which case the
    /// request should not be written. If the waiter gives up later, the id
    /// is reported on `on_abandon` so the originating POST stream can tell
    /// the client (#1705).
    pub(super) fn add_pending_request(
        &self,
        id: RequestId,
        response_tx: oneshot::Sender<Result<serde_json::Value>>,
        on_abandon: AbandonSender,
    ) -> bool {
        self.pending_requests.register(id, response_tx, on_abandon)
    }

    /// Complete a pending request with a response
    pub(super) fn complete_pending_request(
        &self,
        id: &RequestId,
        result: Result<serde_json::Value>,
    ) -> Completion {
        self.pending_requests.complete(id, result)
    }

    /// Fail request-scoped client requests whose originating POST can no
    /// longer reach the client.
    pub(super) fn fail_pending_requests(&self, ids: &[RequestId], message: &str) {
        self.pending_requests.fail(ids, message);
    }

    /// Resolve request-scoped client requests whose originating POST
    /// finished while its stream is still open. Returns the abandoned ids to
    /// cancel on that stream; requests something still waits on are failed
    /// instead, never both. See [`PendingClientRequests::settle`].
    pub(super) fn settle_pending_requests(
        &self,
        ids: &[RequestId],
        message: &str,
    ) -> Vec<RequestId> {
        self.pending_requests.settle(ids, message)
    }

    /// Mark the session terminated when the returned guard drops. Taken
    /// whenever the session leaves the live map.
    ///
    /// Ending a stream prompts the client to reconnect, and a stored record
    /// that is still there would restore the session being removed. The guard
    /// is therefore held until the record is deleted. Because it is a guard,
    /// the signal also fires if the store fails or the removal is dropped
    /// midway, as when a client disconnects during its DELETE.
    #[must_use = "dropping the guard terminates the session immediately"]
    fn terminate_on_drop(&self) -> DropGuard {
        self.terminated.clone().drop_guard()
    }
}

impl Drop for Session {
    /// A session can go away without leaving the live map through
    /// [`Session::terminate_on_drop`], for example when it was never stored
    /// there.
    ///
    /// This cannot end a stream before the stored record is deleted. An open
    /// GET stream, and the task that writes an associated POST stream, each
    /// hold an `Arc` of the session, so it is not dropped while one is open.
    fn drop(&mut self) {
        self.terminated.cancel();
    }
}

/// Forward a session's router notifications to its SSE broadcast channel
/// until `terminated` fires. The GET stream ends on the same token with events
/// still pending (#1754), so what is queued by then is dropped.
///
/// Waiting for the senders to drop is not enough: every dynamic registry on
/// the router holds one until the receiver owned by this task is gone, so each
/// side would keep the other alive after the session ended (#1772).
fn spawn_notification_forwarder(
    mut receiver: NotificationReceiver,
    broadcast_tx: broadcast::Sender<String>,
    terminated: CancellationToken,
) {
    tokio::spawn(async move {
        while let Some(notification) = tokio::select! {
            biased;
            () = terminated.cancelled() => None,
            notification = receiver.recv() => notification,
        } {
            if let Some(json) = crate::transport::stdio::serialize_notification(&notification) {
                // Best effort: if no subscribers, the message is dropped
                let _ = broadcast_tx.send(json);
            }
        }
    });
}

/// Default session TTL (30 minutes)
pub const DEFAULT_SESSION_TTL: Duration = Duration::from_secs(30 * 60);

/// Holds a session open against idle cleanup while a POST's exchange runs.
/// See [`Session::begin_exchange`].
pub(super) struct ExchangeGuard {
    session: Arc<Session>,
}

impl ExchangeGuard {
    /// The session this exchange holds open.
    pub(super) fn session(&self) -> &Arc<Session> {
        &self.session
    }
}

impl Drop for ExchangeGuard {
    fn drop(&mut self) {
        // The end of an exchange is activity. Refresh before releasing, so
        // cleanup never sees the count at zero with the idle clock still
        // dating from before the exchange.
        self.session.mark_accessed();
        self.session.active_exchanges.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Default cleanup interval (1 minute)
const DEFAULT_CLEANUP_INTERVAL: Duration = Duration::from_secs(60);

/// Configuration for session management
#[derive(Debug, Clone)]
pub struct SessionConfig {
    /// Time-to-live for inactive sessions.
    ///
    /// Every session request after `initialize` holds the session open
    /// until the response is ready or its associated POST stream ends,
    /// even when sampling is disabled. The idle time counts from the last
    /// access or the end of the last such exchange, whichever is later.
    /// A passive GET notification stream does not hold a session open,
    /// and it ends when the session expires.
    ///
    /// This governs local cleanup only. A record in an external
    /// [`SessionStore`](crate::session_store::SessionStore) keeps the expiry
    /// written at the last request, and a store that enforces its own expiry
    /// may drop it during a long exchange. The next request finds the
    /// session live in this process and saves the record again.
    pub ttl: Duration,
    /// Maximum number of sessions (None = unlimited)
    pub max_sessions: Option<usize>,
    /// How often to run the cleanup task
    pub cleanup_interval: Duration,
    /// Whether to enforce that clients send `notifications/initialized` before
    /// making any non-initialize requests, per the MCP 2025-11-25 spec.
    ///
    /// When `true` (the default), the transport returns a JSON-RPC
    /// `InvalidRequest` error (-32600) to any request received before
    /// `notifications/initialized` on a 2025-11-25 session-based connection.
    ///
    /// Set to `false` to restore the previous lenient behavior, e.g. in
    /// dev/test scenarios where the full MCP handshake is inconvenient.
    pub strict_initialization: bool,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            ttl: DEFAULT_SESSION_TTL,
            max_sessions: None,
            cleanup_interval: DEFAULT_CLEANUP_INTERVAL,
            strict_initialization: true,
        }
    }
}

impl SessionConfig {
    /// Create a new session config with the given TTL
    pub fn with_ttl(ttl: Duration) -> Self {
        Self {
            ttl,
            ..Default::default()
        }
    }

    /// Set the maximum number of sessions
    pub fn max_sessions(mut self, max: usize) -> Self {
        self.max_sessions = Some(max);
        self
    }

    /// Set the cleanup interval
    pub fn cleanup_interval(mut self, interval: Duration) -> Self {
        self.cleanup_interval = interval;
        self
    }

    /// Enable or disable strict initialization enforcement.
    ///
    /// When enabled (default), the transport enforces that clients send
    /// `notifications/initialized` before any other requests on a
    /// 2025-11-25 session-based connection, per the MCP spec. Requests
    /// that arrive before this notification receive a JSON-RPC
    /// `InvalidRequest` error (-32600).
    ///
    /// Disable this for dev/test scenarios where the full MCP handshake
    /// is inconvenient.
    pub fn strict_initialization(mut self, enabled: bool) -> Self {
        self.strict_initialization = enabled;
        self
    }
}

/// Registry coordinating live session runtime state with a pluggable
/// persistent [`SessionStore`](crate::session_store::SessionStore).
///
/// - Runtime state (broadcast channels, pending requests, live services) is
///   kept in the in-process `sessions` map and cannot be serialized.
/// - Persistent metadata (IDs, timestamps, protocol version) is mirrored into
///   the caller-supplied [`SessionStore`]. The default
///   [`MemorySessionStore`](crate::session_store::MemorySessionStore) keeps
///   metadata in-process (same behavior as before this trait existed).
pub(super) struct SessionRegistry {
    pub(super) sessions: Arc<RwLock<HashMap<String, Arc<Session>>>>,
    /// The guard of each session ID that some future holds or waits for.
    guards: Arc<std::sync::Mutex<HashMap<String, GuardEntry>>>,
    /// IDs whose expired session was evicted while their guard was busy.
    /// They are unavailable until the deletion queued for them has run.
    fenced: Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
    /// Admission for work that can outlive its caller.
    background: Arc<tokio::sync::Semaphore>,
    /// Parks a lookup between taking the guard and reading the live map.
    #[cfg(test)]
    pub(super) before_live_lookup: TestPause,
    config: SessionConfig,
    sampling_enabled: bool,
    persistent: Arc<dyn crate::session_store::SessionStore>,
    events: Arc<dyn crate::event_store::EventStore>,
    /// Source for rebuilding services when restoring a session.
    service_source: ServiceSource,
    /// If `true`, a request for an unknown session ID whose record is not
    /// in the persistent store spins up a new session with synthetic
    /// client info instead of returning 404 (see anubis-mcp #125 for the
    /// precedent).
    auto_reinit: bool,
}

/// How long an HTTP request waits for another operation on its session ID.
/// After that it is answered 503: see [`SessionUnavailable`].
pub(super) const SESSION_GUARD_WAIT: Duration = Duration::from_secs(10);

/// How many removals and auto-reinitialization claims may be in progress at
/// once. Each can outlive the request that started it, so each is admitted
/// before it starts and the number of such tasks is bounded.
const MAX_BACKGROUND_SESSION_WORK: usize = 1024;

/// Nothing can be said about the session right now: another operation on its
/// ID did not finish within [`SESSION_GUARD_WAIT`], the ID is fenced until a
/// pending deletion has run, or no background slot is free.
///
/// This is neither "not found" nor a reason to restore or recreate the
/// session. The request is answered 503 and can be retried.
#[derive(Debug)]
pub(super) struct SessionUnavailable;

/// The answer about a session, or that it is not known yet.
type Known<T> = std::result::Result<T, SessionUnavailable>;

/// A point at which a test can park one caller, to run something else
/// exactly there.
#[cfg(test)]
pub(super) struct TestPause {
    armed: std::sync::atomic::AtomicBool,
    reached: tokio::sync::Semaphore,
    resume: tokio::sync::Semaphore,
}

#[cfg(test)]
impl TestPause {
    fn new() -> Self {
        Self {
            armed: false.into(),
            reached: tokio::sync::Semaphore::new(0),
            resume: tokio::sync::Semaphore::new(0),
        }
    }

    /// Park the next caller that passes.
    pub(super) fn arm(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }

    /// Wait until a caller is parked.
    pub(super) async fn reached(&self) {
        self.reached.acquire().await.unwrap().forget();
    }

    pub(super) fn resume(&self) {
        self.resume.add_permits(1);
    }

    async fn pass(&self) {
        if self.armed.swap(false, Ordering::SeqCst) {
            self.reached.add_permits(1);
            self.resume.acquire().await.unwrap().forget();
        }
    }
}

#[derive(Default)]
struct GuardEntry {
    lock: Arc<tokio::sync::Mutex<()>>,
    users: usize,
}

/// Keeps the guard of a session ID registered while a future holds it or
/// waits for it. A future that is dropped lets go of its registration, so an
/// entry never outlives the futures that use it.
struct GuardSlot {
    guards: Arc<std::sync::Mutex<HashMap<String, GuardEntry>>>,
    id: String,
    lock: Arc<tokio::sync::Mutex<()>>,
}

impl Drop for GuardSlot {
    fn drop(&mut self) {
        let mut guards = self.guards.lock().unwrap();
        let entry = guards.get_mut(&self.id).expect("registered guard");
        entry.users -= 1;
        if entry.users == 0 {
            guards.remove(&self.id);
        }
    }
}

/// The guard of one session ID, held.
///
/// Every lookup, restore, record write and removal of an ID holds it, so
/// they exclude each other (#1773). It is owned so that it can move into the
/// task that finishes an admitted removal. The lock is declared first: it is
/// released before the registration, so the entry cannot be replaced while
/// the lock is still held.
struct SessionGuard {
    _lock: tokio::sync::OwnedMutexGuard<()>,
    slot: GuardSlot,
}

impl SessionGuard {
    fn id(&self) -> &str {
        &self.slot.id
    }
}

/// Marks an ID unavailable until dropped.
struct Fence {
    fenced: Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
    id: String,
}

impl Drop for Fence {
    fn drop(&mut self) {
        self.fenced.lock().unwrap().remove(&self.id);
    }
}

/// What the part of a removal that runs after admission needs. It runs in a
/// task of its own when its caller does not wait for it or goes away.
struct Removal {
    sessions: Arc<RwLock<HashMap<String, Arc<Session>>>>,
    persistent: Arc<dyn crate::session_store::SessionStore>,
    events: Arc<dyn crate::event_store::EventStore>,
}

impl Removal {
    /// Take the session out of the live map, which frees its place under
    /// `max_sessions` before any store call.
    async fn evict(&self, id: &str) -> Option<DropGuard> {
        let removed = self.sessions.write().await.remove(id);
        removed.map(|session| session.terminate_on_drop())
    }

    /// Drop the persistent record and buffered events of a session that was
    /// just removed from the live map, if it was in it.
    ///
    /// `termination` ends the session's streams. It drops between the two:
    /// after the record is gone, so that a client reconnecting in response
    /// cannot restore the session, and before the purge, so that the streams
    /// stop buffering events first.
    async fn delete_stored(&self, id: &str, termination: Option<DropGuard>) {
        tracing::debug!(session_id = %id, "Removed session");
        if let Err(e) = self.persistent.delete(id).await {
            tracing::warn!(session_id = %id, error = %e, "Failed to delete session record");
        }
        drop(termination);
        if let Err(e) = self.events.purge_session(id).await {
            tracing::warn!(session_id = %id, error = %e, "Failed to purge session events");
        }
    }
}

/// Start work that must reach its end even if the caller goes away.
///
/// Work that is ready at once completes here, without yielding. Otherwise it
/// moves to a task before this function first suspends, so there is no point
/// at which dropping the caller drops the work. The task's handle is
/// returned for a caller that wants the result.
async fn start<T, F>(work: F) -> std::result::Result<T, tokio::task::JoinHandle<T>>
where
    T: Send + 'static,
    F: Future<Output = T> + Send + 'static,
{
    let mut work = Box::pin(work);
    match futures::poll!(work.as_mut()) {
        std::task::Poll::Ready(output) => Ok(output),
        std::task::Poll::Pending => Err(tokio::spawn(work)),
    }
}

/// Reserve `record.id` in the store for an auto-reinitialized session.
///
/// A store reports a taken ID by giving the record another one. That happens
/// for a live record another instance created since this instance's `load`,
/// and for an expired record the store has not dropped yet, which `load` does
/// not return. Either way the reassigned record is deleted and the ID is left
/// alone: the client gets 404 and initializes a new session.
///
/// Returns the record of the reserved ID, or `None` when the ID is taken.
async fn claim_session_id(
    persistent: &dyn crate::session_store::SessionStore,
    mut record: crate::session_store::SessionRecord,
) -> Option<crate::session_store::SessionRecord> {
    let id = record.id.clone();
    let created = persistent.create(&mut record).await;
    if record.id != id {
        tracing::debug!(session_id = %id, "Requested session ID is taken; not auto-reinitializing");
        // A layered store can create the record and then return an error
        // from its cache, so roll back whatever `create` returned.
        if let Err(error) = persistent.delete(&record.id).await {
            tracing::warn!(session_id = %record.id, %error, "Failed to discard the reassigned session record; it is left to expire");
        }
        return None;
    }
    // Ignore persistence errors; the in-memory session will still work.
    if let Err(e) = created {
        tracing::warn!(session_id = %id, error = %e, "Failed to persist auto-reinitialized session");
    }
    Some(record)
}

impl SessionRegistry {
    pub(super) fn new(
        config: SessionConfig,
        sampling_enabled: bool,
        persistent: Arc<dyn crate::session_store::SessionStore>,
        events: Arc<dyn crate::event_store::EventStore>,
        service_source: ServiceSource,
        auto_reinit: bool,
    ) -> Self {
        Self {
            sessions: Arc::default(),
            guards: Arc::default(),
            fenced: Arc::default(),
            background: Arc::new(tokio::sync::Semaphore::new(MAX_BACKGROUND_SESSION_WORK)),
            #[cfg(test)]
            before_live_lookup: TestPause::new(),
            config,
            sampling_enabled,
            persistent,
            events,
            service_source,
            auto_reinit,
        }
    }

    fn guard_slot(&self, id: &str) -> GuardSlot {
        let mut guards = self.guards.lock().unwrap();
        let entry = guards.entry(id.to_owned()).or_default();
        entry.users += 1;
        GuardSlot {
            guards: Arc::clone(&self.guards),
            id: id.to_owned(),
            lock: Arc::clone(&entry.lock),
        }
    }

    /// Wait for the guard of `id`, however long that takes.
    async fn guard(&self, id: &str) -> SessionGuard {
        let slot = self.guard_slot(id);
        let lock = Arc::clone(&slot.lock).lock_owned().await;
        SessionGuard { _lock: lock, slot }
    }

    /// The guard of `id` if nothing holds it.
    fn try_guard(&self, id: &str) -> Option<SessionGuard> {
        let slot = self.guard_slot(id);
        let lock = Arc::clone(&slot.lock).try_lock_owned().ok()?;
        Some(SessionGuard { _lock: lock, slot })
    }

    /// Wait for the guard of `id` on behalf of an HTTP request: for at most
    /// [`SESSION_GUARD_WAIT`], and not at all for an ID that is already
    /// fenced. Holding the guard says nothing about the fence, which can be
    /// set at any time while the guard is busy: see
    /// [`live_unless_fenced`](Self::live_unless_fenced).
    async fn guard_for_request(&self, id: &str) -> Known<SessionGuard> {
        if self.fenced.lock().unwrap().contains(id) {
            return Err(SessionUnavailable);
        }
        tokio::time::timeout(SESSION_GUARD_WAIT, self.guard(id))
            .await
            .map_err(|_| {
                tracing::warn!(session_id = %id, "Timed out waiting for another operation on the session");
                SessionUnavailable
            })
    }

    /// The live session of `id`, read together with the fence.
    ///
    /// Idle cleanup evicts a session whose guard is busy and fences its ID
    /// under the write lock of the live map. Reading both under that lock
    /// gives one of three answers: the session, before the eviction; the
    /// fence, after it; or a miss with no fence, which stays true for as long
    /// as the caller holds the guard, because nothing can publish a session
    /// under the ID without it and only a live session gets fenced.
    async fn live_unless_fenced(&self, id: &str) -> Known<Option<Arc<Session>>> {
        let sessions = self.sessions.read().await;
        if self.fenced.lock().unwrap().contains(id) {
            return Err(SessionUnavailable);
        }
        Ok(sessions.get(id).cloned())
    }

    /// Reserve a slot for work that can outlive its caller, if one is free.
    fn background_slot(&self) -> Known<tokio::sync::OwnedSemaphorePermit> {
        Arc::clone(&self.background)
            .try_acquire_owned()
            .map_err(|_| {
                tracing::warn!("Too many session removals in progress");
                SessionUnavailable
            })
    }

    fn removal(&self) -> Removal {
        Removal {
            sessions: Arc::clone(&self.sessions),
            persistent: Arc::clone(&self.persistent),
            events: Arc::clone(&self.events),
        }
    }

    async fn is_live(&self, session: &Session) -> bool {
        self.sessions
            .read()
            .await
            .get(&session.id)
            .is_some_and(|live| std::ptr::eq(live.as_ref(), session))
    }

    /// Number of session IDs whose guard is registered, held or awaited.
    #[cfg(test)]
    pub(super) fn guard_entries(&self) -> usize {
        self.guards.lock().unwrap().len()
    }

    /// Number of futures that hold or wait for the guard of `id`. One more
    /// than before means a request has queued for it.
    #[cfg(test)]
    pub(super) fn guard_users(&self, id: &str) -> usize {
        let guards = self.guards.lock().unwrap();
        guards.get(id).map_or(0, |entry| entry.users)
    }

    /// Take every background slot, as if that much work were in progress.
    #[cfg(test)]
    pub(super) fn exhaust_background(&self) -> tokio::sync::OwnedSemaphorePermit {
        Arc::clone(&self.background)
            .try_acquire_many_owned(MAX_BACKGROUND_SESSION_WORK as u32)
            .unwrap()
    }

    /// Build a SessionRecord reflecting the given live Session.
    async fn record_for(&self, session: &Session) -> crate::session_store::SessionRecord {
        let protocol_version = session.protocol_version.read().await.clone();
        let last_accessed = session.last_accessed();
        let mut record = crate::session_store::SessionRecord::new(
            session.id.clone(),
            protocol_version,
            self.config.ttl,
        );
        // Populate the client identity / capabilities advertised at
        // initialize time so persisted records faithfully describe the
        // session. These remain `None` until a successful initialize.
        record.client_info = session.client_info.read().await.clone();
        record.client_capabilities = session.client_capabilities.read().await.clone();
        // The principal is what lets a session restored on another instance
        // keep enforcing the binding.
        record.principal = session.principal.clone();
        // Convert from monotonic Instant to SystemTime approximation.
        let now = std::time::SystemTime::now();
        let created_ago = session.created_at.elapsed();
        let last_accessed_ago = last_accessed.elapsed();
        record.created_at = now.checked_sub(created_ago).unwrap_or(now);
        record.last_accessed = now.checked_sub(last_accessed_ago).unwrap_or(now);
        record.expires_at = record.last_accessed + self.config.ttl;
        record
    }

    /// Persist metadata for a newly created session, logging on failure.
    ///
    /// Persistence errors are intentionally non-fatal: the live runtime
    /// session is already registered locally, so the transport can continue
    /// serving requests even if the external store is briefly unavailable.
    async fn persist_new(&self, session: &Session) {
        let Ok(_guard) = self.guard_for_request(&session.id).await else {
            return;
        };
        // Removed in the meantime: writing now would bring the record back.
        if !self.is_live(session).await {
            return;
        }
        let record = self.record_for(session).await;
        if let Err(e) = self.persistent.create(&mut record.clone()).await {
            tracing::warn!(session_id = %session.id, error = %e, "Failed to persist session record");
        }
    }

    /// Persist an update to an existing session's record (upsert).
    ///
    /// Called after state changes that should be reflected in the persistent
    /// store -- notably a successful `initialize`, so the stored record
    /// carries the client's advertised `client_info` and capabilities.
    /// Failures are logged but non-fatal.
    ///
    /// An initialize can complete after its session was removed. The write is
    /// skipped then, so it cannot bring the record back.
    pub(super) async fn save_record(&self, session: &Session) {
        let Ok(_guard) = self.guard_for_request(&session.id).await else {
            return;
        };
        if self.is_live(session).await {
            self.refresh_record(session).await;
        }
    }

    /// Save the current state of a live session. The caller holds its guard.
    async fn refresh_record(&self, session: &Session) {
        let record = self.record_for(session).await;
        if let Err(e) = self.persistent.save(&record).await {
            tracing::warn!(session_id = %session.id, error = %e, "Failed to save session record");
        }
    }

    /// Create a session for an incoming `initialize` request.
    ///
    /// Only reached from the `is_init` branch of the POST handler, so the
    /// handshake is recorded here, before the request is dispatched. A client
    /// whose `initialized` notification overtakes that dispatch (#458) then
    /// still completes the handshake, while one that never sent `initialize`
    /// has no session for the notification to open.
    pub(super) async fn create(
        &self,
        router: McpRouter,
        service_factory: ServiceFactory,
        principal: Option<String>,
    ) -> Option<Arc<Session>> {
        router.session().mark_handshake_started();

        let session = {
            let mut sessions = self.sessions.write().await;

            // Check max sessions limit
            if let Some(max) = self.config.max_sessions
                && sessions.len() >= max
            {
                tracing::warn!(
                    max_sessions = max,
                    current = sessions.len(),
                    "Session limit reached, rejecting new session"
                );
                return None;
            }

            let session = Arc::new(
                Session::new(
                    router,
                    self.sampling_enabled,
                    service_factory,
                    self.events.clone(),
                )
                .with_principal(principal),
            );
            sessions.insert(session.id.clone(), session.clone());
            tracing::debug!(session_id = %session.id, sampling = self.sampling_enabled, "Created new session");
            session
        };
        self.persist_new(&session).await;
        Some(session)
    }

    pub(super) async fn create_from_service(
        &self,
        service: McpBoxService,
        principal: Option<String>,
    ) -> Option<Arc<Session>> {
        let session = {
            let mut sessions = self.sessions.write().await;

            if let Some(max) = self.config.max_sessions
                && sessions.len() >= max
            {
                tracing::warn!(
                    max_sessions = max,
                    current = sessions.len(),
                    "Session limit reached, rejecting new session"
                );
                return None;
            }

            let session = Arc::new(
                Session::from_service(service, self.events.clone()).with_principal(principal),
            );
            sessions.insert(session.id.clone(), session.clone());
            tracing::debug!(session_id = %session.id, "Created new session from service");
            session
        };
        self.persist_new(&session).await;
        Some(session)
    }

    /// Create a new session with its router already marked as initialized.
    ///
    /// Used by the optional-sessions feature to serve requests from clients
    /// that skip the initialize handshake. These sessions are per-request and
    /// their ID is never returned to the client, so they are left unbound.
    pub(super) async fn create_initialized(
        &self,
        router: McpRouter,
        service_factory: ServiceFactory,
    ) -> Option<Arc<Session>> {
        // Pre-initialize the router's session state so it won't reject requests
        router.session().mark_preinitialized();

        let session = {
            let mut sessions = self.sessions.write().await;

            if let Some(max) = self.config.max_sessions
                && sessions.len() >= max
            {
                return None;
            }

            let session = Arc::new(Session::new(
                router,
                self.sampling_enabled,
                service_factory,
                self.events.clone(),
            ));
            // Pre-initialized sessions bypass the full MCP handshake (they
            // exist for clients that don't track session IDs). Mark the
            // notification as already received so strict_initialization checks
            // don't reject their requests.
            session
                .initialized_notification_received
                .store(true, Ordering::Release);
            sessions.insert(session.id.clone(), session.clone());
            tracing::debug!(session_id = %session.id, "Created pre-initialized session (optional_sessions)");
            session
        };
        self.persist_new(&session).await;
        Some(session)
    }

    /// Create a pre-initialized session from a boxed service.
    pub(super) async fn create_initialized_from_service(
        &self,
        service: McpBoxService,
    ) -> Option<Arc<Session>> {
        let session = {
            let mut sessions = self.sessions.write().await;

            if let Some(max) = self.config.max_sessions
                && sessions.len() >= max
            {
                return None;
            }

            let session = Arc::new(Session::from_service(service, self.events.clone()));
            // Pre-initialized sessions bypass the full MCP handshake; mark the
            // notification as already received.
            session
                .initialized_notification_received
                .store(true, Ordering::Release);
            sessions.insert(session.id.clone(), session.clone());
            tracing::debug!(session_id = %session.id, "Created pre-initialized session from service (optional_sessions)");
            session
        };
        self.persist_new(&session).await;
        Some(session)
    }

    /// Look up the session `id` for a request from `principal`.
    ///
    /// A session bound to a different principal is reported as absent, the
    /// same as an ID that does not exist, and is neither refreshed nor
    /// restored (#1515). The comparison runs before `touch` so a caller that
    /// cannot use a session cannot keep it alive either.
    ///
    /// The whole lookup holds the guard of `id`, the live path included,
    /// because it refreshes the stored record: a removal runs entirely before
    /// or entirely after it. Store calls are awaited here, in the request. A
    /// request that is dropped stops at one of them and lets go of the guard,
    /// with either nothing live or a live session whose record was not
    /// refreshed.
    pub(super) async fn get(
        &self,
        id: &str,
        principal: &SessionPrincipal,
    ) -> Known<Option<Arc<Session>>> {
        let guard = self.guard_for_request(id).await?;
        #[cfg(test)]
        self.before_live_lookup.pass().await;

        // Fast path: the session is live in this process.
        if let Some(session) = self.live_unless_fenced(id).await? {
            if !principal.matches(&session.principal) {
                tracing::debug!(session_id = %id, "Session principal mismatch; treating session as unknown");
                return Ok(None);
            }
            session.touch().await;
            self.refresh_record(&session).await;
            return Ok(Some(session));
        }

        // Slow path #1: the session is unknown locally but the persistent
        // store has a record — rebuild it.
        match self.persistent.load(id).await {
            Ok(Some(record)) => {
                // Check the stored principal before rebuilding anything. A
                // mismatch also skips auto-reinitialization below, which
                // would otherwise hand this ID to the wrong caller. (With
                // `auto_reinit` on, that makes a mismatched ID answer 404
                // where a never-seen ID gets a fresh session.)
                if !principal.matches(&record.principal) {
                    tracing::debug!(session_id = %id, "Session principal mismatch; treating session as unknown");
                    return Ok(None);
                }
                tracing::info!(session_id = %id, "Restoring session from persistent store");
                if let Some(session) = self.restore_from_record(record).await? {
                    return Ok(Some(session));
                }
            }
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(session_id = %id, error = %e, "Failed to load session record");
            }
        }

        // Slow path #2 (opt-in): auto-reinitialize with synthetic client
        // info so the client can continue without a re-handshake. Useful
        // for single-instance restarts where no external store is
        // configured; loses original client identity.
        if self.auto_reinit {
            // The recovered session is bound to the caller that recreated it.
            // A request whose principal cannot be resolved recreates nothing.
            let bound = match principal {
                SessionPrincipal::Resolved(bound) => bound.clone(),
                SessionPrincipal::Invalid => return Ok(None),
            };
            tracing::info!(session_id = %id, "Auto-reinitializing unknown session");
            return self.auto_reinitialize(guard, id, bound).await;
        }

        Ok(None)
    }

    /// Restore a live [`Session`] from a persisted [`SessionRecord`].
    ///
    /// The caller holds the guard of the record's ID. The event counter is
    /// seeded before the session is inserted into the local registry, so new
    /// event IDs don't collide with buffered ones, and the record's
    /// `last_accessed` is refreshed and saved back to the store. Legacy
    /// resource subscription memberships are not persisted; the restored
    /// session starts empty and the client must resubscribe.
    async fn restore_from_record(
        &self,
        record: crate::session_store::SessionRecord,
    ) -> Known<Option<Arc<Session>>> {
        // The highest buffered event ID, so that new SSE events don't
        // collide with ones the client may still replay.
        let last_event_id = self
            .events
            .replay_after(&record.id, 0)
            .await
            .ok()
            .and_then(|events| events.iter().map(|e| e.id).max());

        let session = {
            let mut sessions = self.sessions.write().await;

            // Checked again where the session is published, under the lock
            // the fence is set under.
            if self.fenced.lock().unwrap().contains(&record.id) {
                return Err(SessionUnavailable);
            }

            if let Some(max) = self.config.max_sessions
                && sessions.len() >= max
            {
                tracing::warn!(
                    max_sessions = max,
                    "Session limit reached, cannot restore session"
                );
                return Ok(None);
            }

            // Guard against a concurrent create that beat us here.
            if let Some(existing) = sessions.get(&record.id).cloned() {
                existing.touch().await;
                return Ok(Some(existing));
            }

            let session: Arc<Session> = match &self.service_source {
                ServiceSource::Router { router, factory } => Arc::new(Session::restored(
                    &record,
                    router.with_fresh_session(),
                    self.sampling_enabled,
                    factory.clone(),
                    self.events.clone(),
                )),
                ServiceSource::Service(svc) => {
                    let service = svc.lock().unwrap().clone();
                    Arc::new(Session::from_service_restored(
                        service,
                        &record,
                        self.events.clone(),
                    ))
                }
            };

            if let Some(max_id) = last_event_id {
                session
                    .event_counter
                    .store(max_id + 1, std::sync::atomic::Ordering::SeqCst);
            }
            sessions.insert(record.id.clone(), session.clone());
            tracing::debug!(session_id = %session.id, "Restored session into local registry");
            session
        };

        // Refresh last_accessed in the store so the record doesn't expire
        // immediately after restore.
        let mut refreshed = record;
        refreshed.touch(self.config.ttl);
        if let Err(e) = self.persistent.save(&refreshed).await {
            tracing::warn!(session_id = %refreshed.id, error = %e, "Failed to refresh restored session record");
        }

        Ok(Some(session))
    }

    /// Create a new session with the requested ID and synthetic client
    /// info, skipping the initialize handshake. Used when `auto_reinit`
    /// is enabled and no stored record exists.
    ///
    /// Loses the original client's identity and capabilities — the server
    /// sees a session from client `"auto-recovered"`. Answers `None`, a 404,
    /// when the store holds a record under the ID after all: see
    /// [`claim_session_id`].
    async fn auto_reinitialize(
        &self,
        guard: SessionGuard,
        id: &str,
        principal: Option<String>,
    ) -> Known<Option<Arc<Session>>> {
        let mut record = crate::session_store::SessionRecord::new(
            id.to_string(),
            LATEST_PROTOCOL_VERSION.to_string(),
            self.config.ttl,
        );
        record.client_info = Some(crate::protocol::Implementation {
            name: "auto-recovered".into(),
            version: "unknown".into(),
            title: None,
            description: None,
            icons: None,
            website_url: None,
            meta: None,
        });
        record.client_capabilities = Some(crate::protocol::ClientCapabilities::default());
        record.principal = principal;

        // Persist first so a concurrent request sees the record. A store can
        // commit the record under another ID and still be busy when the
        // caller disconnects, so the claim and its rollback are one piece of
        // work that owns the guard and runs to its end. The guard comes back
        // with the result, for the restore that follows.
        let slot = self.background_slot()?;
        let persistent = Arc::clone(&self.persistent);
        let claim = start(async move {
            let _slot = slot;
            let claimed = claim_session_id(persistent.as_ref(), record).await;
            (claimed, guard)
        });
        let (claimed, _guard) = match claim.await {
            Ok(done) => done,
            Err(task) => task.await.map_err(|error| {
                tracing::warn!(session_id = %id, %error, "Session auto-reinitialization failed");
                SessionUnavailable
            })?,
        };
        match claimed {
            Some(record) => self.restore_from_record(record).await,
            None => Ok(None),
        }
    }

    /// End the session `id`. Returns `false` only if no session is live
    /// under it.
    ///
    /// Waits, with no bound, for a background slot and for the guard, so a
    /// busy ID is reported neither as absent nor as removed before it is.
    pub(super) async fn remove(&self, id: &str) -> bool {
        let Ok(slot) = Arc::clone(&self.background).acquire_owned().await else {
            return false;
        };
        let guard = self.guard(id).await;
        if !self.sessions.read().await.contains_key(id) {
            return false;
        }
        self.remove_admitted(guard, slot).await;
        true
    }

    /// Remove the session `id` on behalf of a request from `principal`.
    ///
    /// A session bound to a different principal is left in place and reported
    /// as not removed, the same as an ID that does not exist.
    ///
    /// An ID that is not live in this process may still have a record in the
    /// shared [`SessionStore`](crate::session_store::SessionStore), written by
    /// another instance. That record is deleted directly, without restoring
    /// the session, after the same principal check the restore path applies.
    /// Other instances that hold the session in memory are not told: one
    /// that already restored the session keeps it until its TTL passes, and
    /// its next request rewrites the record this deleted.
    ///
    /// Everything up to the admission can be abandoned by a caller that
    /// disconnects, and changes nothing.
    pub(super) async fn remove_for(&self, id: &str, principal: &SessionPrincipal) -> Known<bool> {
        let guard = self.guard_for_request(id).await?;
        let allowed = match self.live_unless_fenced(id).await? {
            Some(session) => principal.matches(&session.principal),
            None => match self.persistent.load(id).await {
                Ok(Some(record)) if !record.is_expired() => principal.matches(&record.principal),
                Ok(_) => return Ok(false),
                Err(e) => {
                    tracing::warn!(session_id = %id, error = %e, "Failed to load session record");
                    return Ok(false);
                }
            },
        };
        if !allowed {
            tracing::debug!(session_id = %id, "Session principal mismatch; treating session as unknown");
            return Ok(false);
        }
        let slot = self.background_slot()?;
        self.remove_admitted(guard, slot).await;
        Ok(true)
    }

    /// Run an admitted removal to its end, even if the caller goes away.
    ///
    /// The work owns the guard. It evicts the session, deletes its record,
    /// ends its streams and purges its events, and only then can another
    /// request for the ID look anything up.
    async fn remove_admitted(&self, guard: SessionGuard, slot: tokio::sync::OwnedSemaphorePermit) {
        let removal = self.removal();
        let work = start(async move {
            let (guard, _slot) = (guard, slot);
            let termination = removal.evict(guard.id()).await;
            removal.delete_stored(guard.id(), termination).await;
        });
        if let Err(task) = work.await
            && let Err(error) = task.await
        {
            tracing::warn!(%error, "Session removal failed");
        }
    }

    /// Route a pre-serialized external notification to live session SSE
    /// broadcast channels.
    ///
    /// Resource updates are limited to subscribed router-backed sessions;
    /// other notification kinds and service-backed sessions preserve the
    /// existing broadcast behavior. Failures to send (no SSE receiver
    /// attached to a session yet) are silent.
    pub(super) async fn broadcast_external_notification(
        &self,
        notification: &ServerNotification,
        json: &str,
    ) {
        let sessions = self.sessions.read().await;
        for session in sessions.values() {
            if session.accepts_external_notification(notification) {
                let _ = session.notifications_tx.send(json.to_string());
            }
        }
    }

    /// Remove expired sessions, returns count of removed sessions
    ///
    /// The sweep does not wait for a removal whose store calls are slow: the
    /// session leaves the live map here, and the rest runs in a task.
    pub(super) async fn cleanup_expired(&self) -> usize {
        let ttl = self.config.ttl;
        let expired = {
            let sessions = self.sessions.read().await;
            let mut expired = Vec::new();
            for (id, session) in sessions.iter() {
                if session.is_expired(ttl).await {
                    expired.push(id.clone());
                }
            }
            expired
        };

        let mut count = 0;
        for id in expired {
            // The rest of a removal can outlive this sweep, so its slot is
            // reserved before the session is touched. With none free, the
            // remaining sessions wait for the next sweep.
            let Ok(slot) = self.background_slot() else {
                break;
            };
            let guard = self.try_guard(&id);
            let (termination, fence) = {
                let mut sessions = self.sessions.write().await;
                let Some(session) = sessions.get(&id) else {
                    continue;
                };
                if !session.is_expired(ttl).await {
                    continue;
                }
                // Another operation holds the guard. The session still
                // gives up its place under `max_sessions` now, and the ID is
                // fenced in the same step: requests for it, those already
                // waiting for the guard included, are answered 503 instead
                // of restoring it from the record that is about to go.
                let fence = guard.is_none().then(|| {
                    self.fenced.lock().unwrap().insert(id.clone());
                    Fence {
                        fenced: Arc::clone(&self.fenced),
                        id: id.clone(),
                    }
                });
                let termination = sessions.remove(&id).map(|s| s.terminate_on_drop());
                (termination, fence)
            };
            tracing::debug!(session_id = %id, "Expired session removed");
            count += 1;

            // A record has normally expired along with its session, but
            // another instance sharing the store may have refreshed it.
            let removal = self.removal();
            match guard {
                Some(guard) => {
                    let _unjoined = start(async move {
                        let (guard, _slot) = (guard, slot);
                        removal.delete_stored(guard.id(), termination).await;
                    })
                    .await;
                }
                None => {
                    let waiting = self.guard_slot(&id);
                    tokio::spawn(async move {
                        let _slot = slot;
                        let lock = Arc::clone(&waiting.lock).lock_owned().await;
                        let guard = SessionGuard {
                            _lock: lock,
                            slot: waiting,
                        };
                        removal.delete_stored(guard.id(), termination).await;
                        // Lift the fence before the guard is released.
                        drop(fence);
                    });
                }
            }
        }
        if count > 0 {
            tracing::info!(expired_count = count, "Session cleanup completed");
        }
        count
    }
}

/// Metadata about an active session.
///
/// Returned by [`SessionHandle::list_sessions()`].
#[derive(Debug, Clone)]
pub struct SessionInfo {
    /// The session ID.
    pub id: String,
    /// How long ago this session was created.
    pub created_at: Duration,
    /// How long ago this session was last accessed.
    pub last_activity: Duration,
}

/// A handle for managing HTTP transport sessions and final subscription streams.
///
/// Obtained from [`HttpTransport::into_router_with_handle()`] or
/// [`HttpTransport::into_router_at_with_handle()`]. The handle is cheap to
/// clone and can be shared across threads.
///
/// # Example
///
/// ```rust,ignore
/// use tower_mcp::transport::http::HttpTransport;
///
/// let transport = HttpTransport::new(router);
/// let (router, handle) = transport.into_router_with_handle();
///
/// // Later, in an admin endpoint:
/// let count = handle.session_count().await;
/// for info in handle.list_sessions().await {
///     println!("{}: created {:?} ago", info.id, info.created_at);
/// }
/// handle.terminate_session("session-id").await;
///
/// // During graceful server shutdown (with the `stateless` feature):
/// handle.close_subscriptions();
/// ```
#[derive(Clone)]
pub struct SessionHandle {
    pub(super) store: Arc<SessionRegistry>,
    #[cfg(feature = "stateless")]
    pub(super) modern_subscriptions: Arc<ModernSubscriptionRegistry>,
}

impl SessionHandle {
    /// Returns the number of currently active sessions.
    pub async fn session_count(&self) -> usize {
        self.store.sessions.read().await.len()
    }

    /// Returns metadata for all active sessions.
    pub async fn list_sessions(&self) -> Vec<SessionInfo> {
        let sessions = self.store.sessions.read().await;
        let mut infos = Vec::with_capacity(sessions.len());
        for session in sessions.values() {
            let last_accessed = session.last_accessed();
            infos.push(SessionInfo {
                id: session.id.clone(),
                created_at: session.created_at.elapsed(),
                last_activity: last_accessed.elapsed(),
            });
        }
        infos
    }

    /// Terminates a session by ID, returning `true` if the session existed.
    ///
    /// The session's open GET notification stream ends with it.
    pub async fn terminate_session(&self, id: &str) -> bool {
        self.store.remove(id).await
    }

    /// Returns the number of active final-protocol subscription streams.
    #[cfg(feature = "stateless")]
    pub fn subscription_count(&self) -> usize {
        self.modern_subscriptions.len()
    }

    /// Gracefully finish every active final-protocol subscription stream.
    ///
    /// Each stream receives its terminal `SubscriptionsListenResult` before
    /// closing. Returns the number of streams that were drained.
    #[cfg(feature = "stateless")]
    pub fn close_subscriptions(&self) -> usize {
        self.modern_subscriptions.close_all()
    }
}
