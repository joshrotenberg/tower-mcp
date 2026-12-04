//! Core proxy service implementing `Service<RouterRequest>`.

use std::convert::Infallible;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use futures::stream::{FuturesUnordered, Stream};

use tokio::sync::{RwLock, mpsc};
use tower::ServiceExt;
use tower::util::BoxCloneService;
use tower_service::Service;

use crate::client::{ClientTransport, McpClient};
use crate::protocol::{
    CallToolParams, Content, GetPromptParams, Implementation, InitializeResult, ListPromptsResult,
    ListResourceTemplatesResult, ListResourcesResult, ListToolsResult, McpRequest, McpResponse,
    PromptDefinition, PromptsCapability, ReadResourceParams, RequestId, ResourceDefinition,
    ResourceTemplateDefinition, ResourcesCapability, ServerCapabilities, ToolDefinition,
    ToolsCapability,
};
use crate::router::{Extensions, RouterRequest, RouterResponse};
use crate::transport::CatchError;
use tower_mcp_types::JsonRpcError;

use super::backend::{
    Backend, BackendService, BackendSetupOptions, CachedCapabilities, ListChanged,
};

/// A backend entry in the proxy, combining cached capabilities with a
/// type-erased service for dispatching routed requests.
#[derive(Clone)]
pub(crate) struct BackendEntry {
    pub namespace: String,
    pub separator: String,
    pub cache: Arc<RwLock<CachedCapabilities>>,
    /// Type-erased service for dispatching call_tool, read_resource, get_prompt.
    /// Middleware layers are applied before type-erasure.
    pub service: BoxCloneService<RouterRequest, RouterResponse, Infallible>,
}

impl BackendEntry {
    /// Create from a Backend using its default BackendService (no middleware).
    pub fn from_backend(backend: &Backend) -> Self {
        Self {
            namespace: backend.namespace.clone(),
            separator: backend.separator.clone(),
            cache: Arc::clone(&backend.cache),
            service: BoxCloneService::new(backend.service()),
        }
    }

    /// Create from a Backend with a custom (already-layered) service.
    pub fn from_backend_with_service(
        backend: &Backend,
        service: BoxCloneService<RouterRequest, RouterResponse, Infallible>,
    ) -> Self {
        Self {
            namespace: backend.namespace.clone(),
            separator: backend.separator.clone(),
            cache: Arc::clone(&backend.cache),
            service,
        }
    }

    /// Extract the `Send`-safe info that async handlers use.
    fn info(&self) -> EntryInfo {
        EntryInfo {
            namespace: self.namespace.clone(),
            separator: self.separator.clone(),
            cache: Arc::clone(&self.cache),
        }
    }

    /// Strip the namespace prefix from a name, if it matches.
    fn strip_prefix<'a>(&self, name: &'a str) -> Option<&'a str> {
        let prefix = format!("{}{}", self.namespace, self.separator);
        name.strip_prefix(&prefix)
    }

    /// Strip the namespace prefix from a URI.
    fn strip_uri_prefix<'a>(&self, uri: &'a str) -> Option<&'a str> {
        let prefix = format!("{}{}", self.namespace, self.separator);
        uri.strip_prefix(&prefix)
    }
}

/// An MCP proxy that aggregates multiple backend servers.
///
/// Implements `Service<RouterRequest>` so it can be used with any tower-mcp
/// transport (HTTP, WebSocket, stdio) and composed with tower middleware.
///
/// Each backend's capabilities are namespaced to avoid collisions, and
/// individual backends can have their own Tower middleware stack applied
/// via [`McpProxyBuilder::backend_layer()`](super::McpProxyBuilder::backend_layer).
///
/// Backends can be added dynamically at runtime via [`add_backend()`](Self::add_backend).
/// All clones of the proxy share the same backend list, so additions are
/// immediately visible to all request handlers.
#[derive(Clone)]
pub struct McpProxy {
    pub(super) shared: Arc<McpProxyShared>,
    /// Per-backend entries with type-erased services. Shared across all clones
    /// via `Arc<Mutex<_>>`. The mutex is only held during synchronous routing
    /// and cloning operations (microseconds), never across await points.
    pub(super) entries: Arc<Mutex<Vec<BackendEntry>>>,
}

/// Shared, `Send + Sync` state for the proxy (no `BoxCloneService`).
pub(super) struct McpProxyShared {
    name: String,
    version: String,
    pub(super) backends: RwLock<Vec<Backend>>,
    /// Optional sender for forwarding list-changed notifications downstream.
    pub(super) notification_tx: Option<crate::context::NotificationSender>,
    /// Aggregated or custom instructions for the initialize response.
    instructions: Option<String>,
    /// Separator used for namespace prefixing.
    separator: String,
}

/// Health status of a single backend.
#[derive(Debug, Clone)]
pub struct BackendHealth {
    /// The backend's namespace.
    pub namespace: String,
    /// Whether the backend responded to a ping.
    pub healthy: bool,
}

/// Namespace + cache extracted from a `BackendEntry` for `Send`-safe async use.
/// Both fields are `Send + Sync`, so futures holding these can cross thread boundaries.
struct EntryInfo {
    namespace: String,
    separator: String,
    cache: Arc<RwLock<CachedCapabilities>>,
}

/// Error returned when adding a dynamic backend fails.
#[derive(Debug)]
pub enum AddBackendError {
    /// The namespace is already in use by an existing backend.
    DuplicateNamespace(String),
    /// The namespace would create an ambiguous prefix with an existing backend.
    AmbiguousPrefix {
        /// Namespace requested for the backend being added.
        new_namespace: String,
        /// Existing namespace whose prefix would conflict.
        existing_namespace: String,
    },
    /// Failed to connect the transport.
    Connect(crate::error::Error),
    /// Failed during initialization or initial capability discovery.
    /// Discovery errors identify the phase in the accompanying error.
    Initialize(crate::error::Error),
}

impl fmt::Display for AddBackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateNamespace(ns) => write!(f, "namespace \"{}\" already exists", ns),
            Self::AmbiguousPrefix {
                new_namespace,
                existing_namespace,
            } => write!(
                f,
                "namespace \"{}\" creates ambiguous prefix with \"{}\"",
                new_namespace, existing_namespace
            ),
            Self::Connect(e) => write!(f, "failed to connect: {}", e),
            Self::Initialize(e) => write!(f, "failed to initialize: {}", e),
        }
    }
}

impl std::error::Error for AddBackendError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Connect(error) | Self::Initialize(error) => Some(error),
            Self::DuplicateNamespace(_) | Self::AmbiguousPrefix { .. } => None,
        }
    }
}

/// A backend that is connected and initialized but not yet published.
struct StagedBackend {
    backend: Backend,
    invalidation_rx: mpsc::Receiver<ListChanged>,
}

/// What a commit does with an existing backend of the same namespace.
#[derive(Clone, Copy)]
enum CommitMode {
    /// The namespace must be free.
    Add,
    /// An existing backend of the namespace is replaced in place.
    Replace,
}

/// The routing entry for `backend` with `layer` applied to its service.
fn layered_entry<L>(backend: &Backend, layer: L) -> BackendEntry
where
    L: tower::Layer<BackendService> + Send + 'static,
    L::Service: Service<RouterRequest, Response = RouterResponse> + Clone + Send + 'static,
    <L::Service as Service<RouterRequest>>::Error: fmt::Display + Send,
    <L::Service as Service<RouterRequest>>::Future: Send,
{
    let caught = CatchError::new(layer.layer(backend.service()));
    BackendEntry::from_backend_with_service(backend, BoxCloneService::new(caught))
}

impl McpProxy {
    /// Create a builder for configuring the proxy.
    pub fn builder(name: impl Into<String>, version: impl Into<String>) -> super::McpProxyBuilder {
        super::McpProxyBuilder::new(name, version)
    }

    /// Create a new proxy with the given backends and entries (called by builder).
    pub(crate) fn new(
        name: String,
        version: String,
        backends: Vec<Backend>,
        entries: Vec<BackendEntry>,
        notification_tx: Option<crate::context::NotificationSender>,
        instructions: Option<String>,
        separator: String,
    ) -> Self {
        Self {
            shared: Arc::new(McpProxyShared {
                name,
                version,
                backends: RwLock::new(backends),
                notification_tx,
                instructions,
                separator,
            }),
            entries: Arc::new(Mutex::new(entries)),
        }
    }

    /// Add a backend dynamically from a [`ClientTransport`].
    ///
    /// The transport is connected, the MCP initialize handshake runs, and
    /// capabilities are discovered before the backend is published. The new
    /// backend is then visible to all clones of this proxy at once.
    ///
    /// Membership changes ([`add_backend`](Self::add_backend),
    /// [`remove_backend`](Self::remove_backend),
    /// [`replace_backend`](Self::replace_backend) and their variants)
    /// are serialized at a single commit point and take effect in the
    /// order they commit. The namespace is checked before connecting and again
    /// at commit, since another call may have claimed it in the meantime.
    /// Dropping the returned future before commit publishes nothing.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The namespace is already in use
    /// - The namespace creates an ambiguous prefix with an existing backend
    /// - The transport fails to connect
    /// - The MCP initialize handshake fails
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// proxy.add_backend("new-db", StdioClientTransport::spawn("db-server", &[]).await?).await?;
    /// // New backend is immediately available for requests
    /// ```
    pub async fn add_backend(
        &self,
        namespace: impl Into<String>,
        transport: impl ClientTransport,
    ) -> Result<(), AddBackendError> {
        self.change_backend(
            namespace.into(),
            async { Ok(transport) },
            None,
            CommitMode::Add,
            BackendEntry::from_backend,
        )
        .await
    }

    /// Like [`add_backend`](Self::add_backend), with bounded setup and capability-aware discovery.
    pub async fn add_backend_with_options<T: ClientTransport>(
        &self,
        namespace: impl Into<String>,
        transport: impl Future<Output = crate::error::Result<T>> + Send,
        options: BackendSetupOptions,
    ) -> Result<(), AddBackendError> {
        self.change_backend(
            namespace.into(),
            transport,
            Some(options),
            CommitMode::Add,
            BackendEntry::from_backend,
        )
        .await
    }

    /// Add a backend dynamically with a custom middleware-wrapped service.
    ///
    /// Like [`add_backend()`](Self::add_backend), but applies a Tower layer
    /// to the backend's dispatch service before adding it.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use std::time::Duration;
    /// use tower::timeout::TimeoutLayer;
    ///
    /// proxy.add_backend_with_layer(
    ///     "slow-api",
    ///     transport,
    ///     TimeoutLayer::new(Duration::from_secs(60)),
    /// ).await?;
    /// ```
    pub async fn add_backend_with_layer<L>(
        &self,
        namespace: impl Into<String>,
        transport: impl ClientTransport,
        layer: L,
    ) -> Result<(), AddBackendError>
    where
        L: tower::Layer<BackendService> + Send + 'static,
        L::Service: Service<RouterRequest, Response = RouterResponse> + Clone + Send + 'static,
        <L::Service as Service<RouterRequest>>::Error: fmt::Display + Send,
        <L::Service as Service<RouterRequest>>::Future: Send,
    {
        self.change_backend(
            namespace.into(),
            async { Ok(transport) },
            None,
            CommitMode::Add,
            |backend| layered_entry(backend, layer),
        )
        .await
    }

    /// Like [`add_backend_with_layer`](Self::add_backend_with_layer), with bounded setup and capability-aware discovery.
    pub async fn add_backend_with_options_and_layer<T: ClientTransport, L>(
        &self,
        namespace: impl Into<String>,
        transport: impl Future<Output = crate::error::Result<T>> + Send,
        options: BackendSetupOptions,
        layer: L,
    ) -> Result<(), AddBackendError>
    where
        L: tower::Layer<BackendService> + Send + 'static,
        L::Service: Service<RouterRequest, Response = RouterResponse> + Clone + Send + 'static,
        <L::Service as Service<RouterRequest>>::Error: fmt::Display + Send,
        <L::Service as Service<RouterRequest>>::Future: Send,
    {
        self.change_backend(
            namespace.into(),
            transport,
            Some(options),
            CommitMode::Add,
            |backend| layered_entry(backend, layer),
        )
        .await
    }

    /// Validate that a namespace can be added without conflicts.
    ///
    /// `replacing` names a namespace whose existing backend is about to be
    /// replaced, so it does not count as a conflict with itself.
    fn validate_namespace(
        &self,
        namespace: &str,
        separator: &str,
        entries: &[BackendEntry],
        replacing: Option<&str>,
    ) -> Result<(), AddBackendError> {
        let new_prefix = format!("{}{}", namespace, separator);

        for entry in entries {
            if replacing == Some(entry.namespace.as_str()) {
                continue;
            }
            if entry.namespace == namespace {
                return Err(AddBackendError::DuplicateNamespace(namespace.to_string()));
            }
            let existing_prefix = format!("{}{}", entry.namespace, entry.separator);
            if new_prefix.starts_with(&existing_prefix) || existing_prefix.starts_with(&new_prefix)
            {
                return Err(AddBackendError::AmbiguousPrefix {
                    new_namespace: namespace.to_string(),
                    existing_namespace: entry.namespace.clone(),
                });
            }
        }
        Ok(())
    }

    /// Early namespace check, so a doomed add fails before connecting.
    fn check_namespace(
        &self,
        namespace: &str,
        replacing: Option<&str>,
    ) -> Result<(), AddBackendError> {
        let entries = self.entries.lock().expect("entries lock poisoned");
        self.validate_namespace(namespace, &self.shared.separator, &entries, replacing)
    }

    async fn change_backend<T: ClientTransport>(
        &self,
        namespace: String,
        transport: impl Future<Output = crate::error::Result<T>> + Send,
        options: Option<BackendSetupOptions>,
        mode: CommitMode,
        make_entry: impl FnOnce(&Backend) -> BackendEntry + Send,
    ) -> Result<(), AddBackendError> {
        let replacing = match mode {
            CommitMode::Add => None,
            CommitMode::Replace => Some(namespace.as_str()),
        };
        self.check_namespace(&namespace, replacing)?;
        let staged = self.stage(namespace, transport, options).await?;
        let entry = make_entry(&staged.backend);
        self.commit(staged, entry, mode).await
    }

    /// Connect, initialize, and discover a backend without publishing it.
    ///
    /// Nothing shared is touched here, so a failure or a dropped future
    /// leaves the proxy exactly as it was.
    async fn stage<T: ClientTransport>(
        &self,
        namespace: String,
        transport: impl Future<Output = crate::error::Result<T>> + Send,
        options: Option<BackendSetupOptions>,
    ) -> Result<StagedBackend, AddBackendError> {
        let (invalidation_tx, invalidation_rx) = mpsc::channel(16);
        let mut backend = Backend::connect(
            namespace,
            transport,
            self.shared.separator.clone(),
            invalidation_tx,
            options,
        )
        .await
        .map_err(AddBackendError::Connect)?;

        backend
            .finish_setup(&self.shared.name, &self.shared.version, options)
            .await
            .map_err(AddBackendError::Initialize)?;

        Ok(StagedBackend {
            backend,
            invalidation_rx,
        })
    }

    /// Publish a staged backend.
    ///
    /// This is the single commit point for membership changes. The
    /// `backends` write lock is taken first and is the only `.await` before
    /// both lists change, and both change with no `.await` between them, so
    /// commits are serialized, a dropped future either changed nothing or
    /// changed both lists, and routing never sees one list ahead of the other.
    async fn commit(
        &self,
        staged: StagedBackend,
        entry: BackendEntry,
        mode: CommitMode,
    ) -> Result<(), AddBackendError> {
        let StagedBackend {
            backend,
            invalidation_rx,
        } = staged;
        let backend_id = backend.id;
        let namespace = backend.namespace.clone();
        let separator = self.shared.separator.clone();

        // The replaced backend, if any, is dropped only after both locks are
        // released.
        let _replaced = {
            let mut backends = self.shared.backends.write().await;
            let mut entries = self.entries.lock().expect("entries lock poisoned");
            match mode {
                CommitMode::Add => {
                    self.validate_namespace(&namespace, &separator, &entries, None)?;
                    entries.push(entry);
                    backends.push(backend);
                    None
                }
                CommitMode::Replace => {
                    self.validate_namespace(&namespace, &separator, &entries, Some(&namespace))?;
                    match entries.iter().position(|e| e.namespace == namespace) {
                        Some(i) => entries[i] = entry,
                        None => entries.push(entry),
                    }
                    match backends.iter().position(|b| b.namespace == namespace) {
                        Some(i) => Some(std::mem::replace(&mut backends[i], backend)),
                        None => {
                            backends.push(backend);
                            None
                        }
                    }
                }
            }
        };

        self.spawn_invalidation_watcher(backend_id, invalidation_rx);
        self.notify_all_changed().await;
        Ok(())
    }

    /// Spawn a background task that watches for list-changed notifications
    /// from a backend and refreshes the cache.
    ///
    /// The watcher follows the backend by [`Backend::id`], not by position or
    /// namespace: once that backend is removed or replaced it exits rather
    /// than refreshing whichever backend took its place. The `backends` lock
    /// is released before any refresh call, so a slow backend cannot hold up
    /// a membership change.
    pub(super) fn spawn_invalidation_watcher(
        &self,
        backend_id: u64,
        mut rx: mpsc::Receiver<ListChanged>,
    ) {
        let shared = Arc::clone(&self.shared);
        tokio::spawn(async move {
            while let Some(changed) = rx.recv().await {
                let backend = {
                    let backends = shared.backends.read().await;
                    match backends.iter().find(|b| b.id == backend_id) {
                        Some(backend) => backend.clone(),
                        None => break,
                    }
                };
                tracing::debug!(
                    namespace = %backend.namespace,
                    kind = ?changed,
                    "Backend list changed, refreshing cache"
                );
                match changed {
                    ListChanged::Tools => {
                        backend.refresh_tools().await;
                        if let Some(tx) = &shared.notification_tx {
                            let _ = tx
                                .send(crate::context::ServerNotification::ToolsListChanged)
                                .await;
                        }
                    }
                    ListChanged::Resources => {
                        backend.refresh_resources().await;
                        if let Some(tx) = &shared.notification_tx {
                            let _ = tx
                                .send(crate::context::ServerNotification::ResourcesListChanged)
                                .await;
                        }
                    }
                    ListChanged::Prompts => {
                        backend.refresh_prompts().await;
                        if let Some(tx) = &shared.notification_tx {
                            let _ = tx
                                .send(crate::context::ServerNotification::PromptsListChanged)
                                .await;
                        }
                    }
                }
            }
        });
    }

    /// Remove a backend by namespace name.
    ///
    /// The backend's tools, resources, and prompts are immediately removed from
    /// aggregated lists. Downstream clients are notified via list-changed
    /// notifications.
    ///
    /// Returns `true` if the backend was found and removed, `false` if no
    /// backend with that namespace exists.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// if proxy.remove_backend("old-db").await {
    ///     println!("Backend removed");
    /// }
    /// ```
    pub async fn remove_backend(&self, namespace: &str) -> bool {
        // Same commit point as `commit`: the write lock first, then both
        // lists with no `.await` in between. Dropping the removed Backend
        // drops its invalidation sender, which ends its watcher.
        let removed = {
            let mut backends = self.shared.backends.write().await;
            let mut entries = self.entries.lock().expect("entries lock poisoned");
            let before = entries.len();
            entries.retain(|e| e.namespace != namespace);
            let found = entries.len() < before;
            let mut removed = Vec::new();
            backends.retain(|b| {
                if b.namespace == namespace {
                    removed.push(b.clone());
                    false
                } else {
                    true
                }
            });
            found.then_some(removed)
        };

        if removed.is_none() {
            return false;
        }
        drop(removed);

        // Notify downstream clients that capabilities changed
        self.notify_all_changed().await;

        tracing::info!(namespace, "Backend removed");
        true
    }

    /// Replace a backend with a new connection under the same namespace.
    ///
    /// The replacement is connected, initialized, and has its capabilities
    /// discovered while the existing backend keeps serving requests. Only
    /// then are routing and backend state switched over together, keeping
    /// the backend's position. If connecting or initializing fails, or the
    /// staging future is dropped before commit, the existing backend
    /// is left in place and keeps serving.
    ///
    /// Replacing a namespace that has no backend adds one. Concurrent
    /// membership changes take effect in commit order (see
    /// [`add_backend`](Self::add_backend)), so of two concurrent replaces of
    /// one namespace the later commit wins, and a replace that commits after
    /// a remove of the same namespace re-adds it.
    ///
    /// # Errors
    ///
    /// Returns an error if the namespace creates an ambiguous prefix with a
    /// different backend, or if the replacement fails to connect or
    /// initialize. In every error case the existing backend is unchanged.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// proxy.replace_backend("db", new_transport).await?;
    /// ```
    pub async fn replace_backend(
        &self,
        namespace: impl Into<String>,
        transport: impl ClientTransport,
    ) -> Result<(), AddBackendError> {
        self.change_backend(
            namespace.into(),
            async { Ok(transport) },
            None,
            CommitMode::Replace,
            BackendEntry::from_backend,
        )
        .await
    }

    /// Like [`replace_backend`](Self::replace_backend), with bounded setup and capability-aware discovery.
    pub async fn replace_backend_with_options<T: ClientTransport>(
        &self,
        namespace: impl Into<String>,
        transport: impl Future<Output = crate::error::Result<T>> + Send,
        options: BackendSetupOptions,
    ) -> Result<(), AddBackendError> {
        self.change_backend(
            namespace.into(),
            transport,
            Some(options),
            CommitMode::Replace,
            BackendEntry::from_backend,
        )
        .await
    }

    /// Replace a backend with a new middleware-wrapped connection.
    ///
    /// Like [`replace_backend()`](Self::replace_backend), with the same
    /// staging and commit guarantees, but applies a Tower layer to the
    /// replacement's dispatch service, as
    /// [`add_backend_with_layer()`](Self::add_backend_with_layer) does.
    pub async fn replace_backend_with_layer<L>(
        &self,
        namespace: impl Into<String>,
        transport: impl ClientTransport,
        layer: L,
    ) -> Result<(), AddBackendError>
    where
        L: tower::Layer<BackendService> + Send + 'static,
        L::Service: Service<RouterRequest, Response = RouterResponse> + Clone + Send + 'static,
        <L::Service as Service<RouterRequest>>::Error: fmt::Display + Send,
        <L::Service as Service<RouterRequest>>::Future: Send,
    {
        self.change_backend(
            namespace.into(),
            async { Ok(transport) },
            None,
            CommitMode::Replace,
            |backend| layered_entry(backend, layer),
        )
        .await
    }

    /// Like [`replace_backend_with_layer`](Self::replace_backend_with_layer), with bounded setup and capability-aware discovery.
    pub async fn replace_backend_with_options_and_layer<T: ClientTransport, L>(
        &self,
        namespace: impl Into<String>,
        transport: impl Future<Output = crate::error::Result<T>> + Send,
        options: BackendSetupOptions,
        layer: L,
    ) -> Result<(), AddBackendError>
    where
        L: tower::Layer<BackendService> + Send + 'static,
        L::Service: Service<RouterRequest, Response = RouterResponse> + Clone + Send + 'static,
        <L::Service as Service<RouterRequest>>::Error: fmt::Display + Send,
        <L::Service as Service<RouterRequest>>::Future: Send,
    {
        self.change_backend(
            namespace.into(),
            transport,
            Some(options),
            CommitMode::Replace,
            |backend| layered_entry(backend, layer),
        )
        .await
    }

    /// Return the namespaces of all currently registered backends.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// let namespaces = proxy.backend_namespaces();
    /// println!("Backends: {:?}", namespaces);
    /// ```
    pub fn backend_namespaces(&self) -> Vec<String> {
        let entries = self.entries.lock().expect("entries lock poisoned");
        entries.iter().map(|e| e.namespace.clone()).collect()
    }

    /// Return the number of currently registered backends.
    pub fn backend_count(&self) -> usize {
        self.entries.lock().expect("entries lock poisoned").len()
    }

    /// Check the health of all backends by pinging them concurrently.
    ///
    /// Returns results in backend snapshot order after all the pings finish.
    pub async fn health_check(&self) -> Vec<BackendHealth> {
        futures::future::join_all(Self::health_probes(self.health_snapshot().await, None)).await
    }

    /// Ping a snapshot of the current backends and yield results as they complete.
    ///
    /// Each probe is bounded by `timeout`, starting when first polled. A failed
    /// or timed-out ping yields `healthy: false`. Poll the stream to drive the
    /// probes. The stream owns the snapshotted connections, so a result may
    /// refer to a backend that has since been removed or replaced. A new call
    /// takes a fresh snapshot. Dropping the stream drops unfinished probes.
    pub async fn health_checks(
        &self,
        timeout: Duration,
    ) -> impl Stream<Item = BackendHealth> + Send + 'static + use<> {
        Self::health_probes(self.health_snapshot().await, Some(timeout))
            .collect::<FuturesUnordered<_>>()
    }

    async fn health_snapshot(&self) -> Vec<(String, Arc<McpClient>)> {
        self.shared
            .backends
            .read()
            .await
            .iter()
            .map(|backend| (backend.namespace.clone(), Arc::clone(&backend.client)))
            .collect()
    }

    fn health_probes(
        snapshot: Vec<(String, Arc<McpClient>)>,
        timeout: Option<Duration>,
    ) -> impl Iterator<Item = impl Future<Output = BackendHealth> + Send + 'static> {
        snapshot
            .into_iter()
            .map(move |(namespace, client)| async move {
                let ping = client.ping();
                let healthy = match timeout {
                    Some(duration) => tokio::time::timeout(duration, ping)
                        .await
                        .is_ok_and(|result| result.is_ok()),
                    None => ping.await.is_ok(),
                };
                BackendHealth { namespace, healthy }
            })
    }

    /// Notify downstream clients that all capability lists have changed.
    async fn notify_all_changed(&self) {
        if let Some(tx) = &self.shared.notification_tx {
            let _ = tx
                .send(crate::context::ServerNotification::ToolsListChanged)
                .await;
            let _ = tx
                .send(crate::context::ServerNotification::ResourcesListChanged)
                .await;
            let _ = tx
                .send(crate::context::ServerNotification::PromptsListChanged)
                .await;
        }
    }

    /// Extract Send-safe info from entries (synchronous, no borrow across await).
    fn entry_infos(entries: &[BackendEntry]) -> Vec<EntryInfo> {
        entries.iter().map(BackendEntry::info).collect()
    }

    /// Route a namespaced name to the correct backend index + stripped name.
    fn route_by_prefix(entries: &[BackendEntry], name: &str) -> Option<(usize, String)> {
        for (i, entry) in entries.iter().enumerate() {
            if let Some(stripped) = entry.strip_prefix(name) {
                return Some((i, stripped.to_string()));
            }
        }
        None
    }

    /// Route a namespaced URI to the correct backend index + stripped URI.
    fn route_by_uri_prefix(entries: &[BackendEntry], uri: &str) -> Option<(usize, String)> {
        for (i, entry) in entries.iter().enumerate() {
            if let Some(stripped) = entry.strip_uri_prefix(uri) {
                return Some((i, stripped.to_string()));
            }
        }
        None
    }
}

impl EntryInfo {
    fn prefixed_name(&self, name: &str) -> String {
        format!("{}{}{}", self.namespace, self.separator, name)
    }

    fn prefixed_uri(&self, uri: &str) -> String {
        format!("{}{}{}", self.namespace, self.separator, uri)
    }

    /// Namespace the URI of a resource link or embedded resource, so that the
    /// client can read it through the proxy.
    fn prefix_content_uri(&self, content: &mut Content) {
        match content {
            // The client opens web links itself, so they must stay valid URLs.
            Content::ResourceLink { uri, .. } if !is_web_uri(uri) => {
                *uri = self.prefixed_uri(uri);
            }
            Content::Resource { resource, .. } => {
                resource.uri = self.prefixed_uri(&resource.uri);
            }
            _ => {}
        }
    }
}

/// Whether a URI has the `http` or `https` scheme.
fn is_web_uri(uri: &str) -> bool {
    uri.split_once("://").is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    })
}

// =========================================================================
// Async handlers that only touch Send+Sync data (no BackendEntry references
// held across .await points).
// =========================================================================

async fn handle_initialize(
    name: String,
    version: String,
    instructions: Option<String>,
    list_changed: bool,
) -> Result<McpResponse, JsonRpcError> {
    Ok(McpResponse::Initialize(InitializeResult {
        protocol_version: "2025-11-25".to_string(),
        server_info: Implementation {
            name,
            version,
            title: None,
            description: None,
            icons: None,
            website_url: None,
            meta: None,
        },
        capabilities: ServerCapabilities {
            // Advertised even while no backend has any: a backend added later
            // can, and clients read capabilities only once.
            tools: Some(ToolsCapability { list_changed }),
            resources: Some(ResourcesCapability {
                subscribe: false,
                list_changed,
            }),
            prompts: Some(PromptsCapability { list_changed }),
            logging: None,
            tasks: None,
            completions: None,
            experimental: None,
            extensions: None,
            ..Default::default()
        },
        instructions,
        meta: None,
    }))
}

async fn handle_list_tools(infos: Vec<EntryInfo>) -> Result<McpResponse, JsonRpcError> {
    let mut tools = Vec::new();
    for info in &infos {
        let cache = info.cache.read().await;
        for t in &cache.tools {
            let mut def: ToolDefinition = t.clone();
            def.name = info.prefixed_name(&def.name);
            tools.push(def);
        }
    }
    Ok(McpResponse::ListTools(ListToolsResult {
        tools,
        next_cursor: None,
        ttl_ms: None,
        cache_scope: None,
        meta: None,
    }))
}

async fn handle_call_tool(
    service: BoxCloneService<RouterRequest, RouterResponse, Infallible>,
    info: EntryInfo,
    stripped_name: String,
    params: CallToolParams,
    id: RequestId,
    extensions: Extensions,
) -> Result<McpResponse, JsonRpcError> {
    let inner_request = McpRequest::CallTool(CallToolParams {
        name: stripped_name,
        arguments: params.arguments,
        input_responses: params.input_responses,
        request_state: params.request_state,
        meta: params.meta,
        task: params.task,
    });

    let final_protocol = crate::router::is_final_protocol_request(&extensions);
    let router_req = RouterRequest {
        id,
        inner: inner_request,
        extensions,
    };

    let resp = service.oneshot(router_req).await.expect("infallible");
    let mut result = resp.inner;
    // A backend on 2026-07-28 may send an explicit `structuredContent: null`.
    // 2025-11-25 and earlier require an object when the field is present, so
    // a peer on those revisions gets the field omitted instead.
    if !final_protocol
        && let Ok(McpResponse::CallTool(call)) = &mut result
        && matches!(call.structured_content, Some(serde_json::Value::Null))
    {
        call.structured_content = None;
    }
    if let Ok(McpResponse::CallTool(call)) = &mut result {
        for content in &mut call.content {
            info.prefix_content_uri(content);
        }
    }
    result
}

async fn handle_list_resources(infos: Vec<EntryInfo>) -> Result<McpResponse, JsonRpcError> {
    let mut resources = Vec::new();
    for info in &infos {
        let cache = info.cache.read().await;
        for r in &cache.resources {
            let mut def: ResourceDefinition = r.clone();
            def.uri = info.prefixed_uri(&def.uri);
            def.name = info.prefixed_name(&def.name);
            resources.push(def);
        }
    }
    Ok(McpResponse::ListResources(ListResourcesResult {
        resources,
        next_cursor: None,
        ttl_ms: None,
        cache_scope: None,
        meta: None,
    }))
}

async fn handle_list_resource_templates(
    infos: Vec<EntryInfo>,
) -> Result<McpResponse, JsonRpcError> {
    let mut resource_templates = Vec::new();
    for info in &infos {
        let cache = info.cache.read().await;
        for rt in &cache.resource_templates {
            let mut def: ResourceTemplateDefinition = rt.clone();
            def.uri_template = info.prefixed_uri(&def.uri_template);
            def.name = info.prefixed_name(&def.name);
            resource_templates.push(def);
        }
    }
    Ok(McpResponse::ListResourceTemplates(
        ListResourceTemplatesResult {
            resource_templates,
            next_cursor: None,
            ttl_ms: None,
            cache_scope: None,
            meta: None,
        },
    ))
}

async fn handle_read_resource(
    service: BoxCloneService<RouterRequest, RouterResponse, Infallible>,
    info: EntryInfo,
    stripped_uri: String,
    params: ReadResourceParams,
    id: RequestId,
    extensions: Extensions,
) -> Result<McpResponse, JsonRpcError> {
    let inner_request = McpRequest::ReadResource(ReadResourceParams {
        uri: stripped_uri.clone(),
        input_responses: params.input_responses,
        request_state: params.request_state,
        meta: params.meta,
    });

    let router_req = RouterRequest {
        id,
        inner: inner_request,
        extensions,
    };

    let resp = service.oneshot(router_req).await.expect("infallible");
    let mut result = resp.inner;
    // The backend names resources by its own URIs. The client can only read
    // the namespaced ones.
    match &mut result {
        Ok(McpResponse::ReadResource(read)) => {
            for content in &mut read.contents {
                content.uri = info.prefixed_uri(&content.uri);
            }
        }
        Ok(_) => {}
        Err(error) => {
            if let Some(uri) = error.data.as_mut().and_then(|data| data.get_mut("uri"))
                && *uri == stripped_uri
            {
                *uri = params.uri.into();
            }
        }
    }
    result
}

async fn handle_list_prompts(infos: Vec<EntryInfo>) -> Result<McpResponse, JsonRpcError> {
    let mut prompts = Vec::new();
    for info in &infos {
        let cache = info.cache.read().await;
        for p in &cache.prompts {
            let mut def: PromptDefinition = p.clone();
            def.name = info.prefixed_name(&def.name);
            prompts.push(def);
        }
    }
    Ok(McpResponse::ListPrompts(ListPromptsResult {
        prompts,
        next_cursor: None,
        ttl_ms: None,
        cache_scope: None,
        meta: None,
    }))
}

async fn handle_get_prompt(
    service: BoxCloneService<RouterRequest, RouterResponse, Infallible>,
    info: EntryInfo,
    stripped_name: String,
    params: GetPromptParams,
    id: RequestId,
    extensions: Extensions,
) -> Result<McpResponse, JsonRpcError> {
    let inner_request = McpRequest::GetPrompt(GetPromptParams {
        name: stripped_name,
        arguments: params.arguments,
        input_responses: params.input_responses,
        request_state: params.request_state,
        meta: params.meta,
    });

    let router_req = RouterRequest {
        id,
        inner: inner_request,
        extensions,
    };

    let resp = service.oneshot(router_req).await.expect("infallible");
    let mut result = resp.inner;
    if let Ok(McpResponse::GetPrompt(prompt)) = &mut result {
        for message in &mut prompt.messages {
            info.prefix_content_uri(&mut message.content);
        }
    }
    result
}

// =========================================================================
// Service implementation
// =========================================================================

impl Service<RouterRequest> for McpProxy {
    type Response = RouterResponse;
    type Error = Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<RouterResponse, Infallible>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, req: RouterRequest) -> Self::Future {
        let request_id = req.id.clone();
        let extensions = req.extensions.clone();

        // Lock entries for synchronous routing and data extraction.
        // The lock is held only for cloning services and extracting EntryInfo —
        // no await points occur while the lock is held.
        let entries = self.entries.lock().expect("entries lock poisoned");

        let result_future: Pin<Box<dyn Future<Output = Result<McpResponse, JsonRpcError>> + Send>> =
            match req.inner {
                McpRequest::Initialize(_params) => {
                    let name = self.shared.name.clone();
                    let version = self.shared.version.clone();
                    let instructions = self.shared.instructions.clone();
                    // List changes reach clients only through this sender.
                    let list_changed = self.shared.notification_tx.is_some();
                    Box::pin(handle_initialize(name, version, instructions, list_changed))
                }
                McpRequest::Ping => Box::pin(async { Ok(McpResponse::Pong(Default::default())) }),
                McpRequest::ListTools(_params) => {
                    let infos = Self::entry_infos(&entries);
                    Box::pin(handle_list_tools(infos))
                }
                McpRequest::CallTool(params) => {
                    match Self::route_by_prefix(&entries, &params.name) {
                        Some((idx, stripped)) => {
                            let service = entries[idx].service.clone();
                            let info = entries[idx].info();
                            Box::pin(handle_call_tool(
                                service,
                                info,
                                stripped,
                                params,
                                request_id.clone(),
                                extensions.clone(),
                            ))
                        }
                        None => Box::pin(async move {
                            Err(JsonRpcError::invalid_params(format!(
                                "Unknown tool: {}",
                                params.name
                            )))
                        }),
                    }
                }
                McpRequest::ListResources(_params) => {
                    let infos = Self::entry_infos(&entries);
                    Box::pin(handle_list_resources(infos))
                }
                McpRequest::ListResourceTemplates(_params) => {
                    let infos = Self::entry_infos(&entries);
                    Box::pin(handle_list_resource_templates(infos))
                }
                McpRequest::ReadResource(params) => {
                    match Self::route_by_uri_prefix(&entries, &params.uri) {
                        Some((idx, stripped)) => {
                            let service = entries[idx].service.clone();
                            let info = entries[idx].info();
                            Box::pin(handle_read_resource(
                                service,
                                info,
                                stripped,
                                params,
                                request_id.clone(),
                                extensions.clone(),
                            ))
                        }
                        None => Box::pin(async move {
                            Err(JsonRpcError::invalid_params(format!(
                                "Unknown resource: {}",
                                params.uri
                            )))
                        }),
                    }
                }
                McpRequest::ListPrompts(_params) => {
                    let infos = Self::entry_infos(&entries);
                    Box::pin(handle_list_prompts(infos))
                }
                McpRequest::GetPrompt(params) => {
                    match Self::route_by_prefix(&entries, &params.name) {
                        Some((idx, stripped)) => {
                            let service = entries[idx].service.clone();
                            let info = entries[idx].info();
                            Box::pin(handle_get_prompt(
                                service,
                                info,
                                stripped,
                                params,
                                request_id.clone(),
                                extensions.clone(),
                            ))
                        }
                        None => Box::pin(async move {
                            Err(JsonRpcError::invalid_params(format!(
                                "Unknown prompt: {}",
                                params.name
                            )))
                        }),
                    }
                }
                _ => Box::pin(async {
                    Err(JsonRpcError::method_not_found(
                        "Method not supported by proxy",
                    ))
                }),
            };

        // Drop the lock before returning the future
        drop(entries);

        Box::pin(async move {
            let result = result_future.await;
            Ok(RouterResponse {
                id: request_id,
                inner: result,
            })
        })
    }
}
