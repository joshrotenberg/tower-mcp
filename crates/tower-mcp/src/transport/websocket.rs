//! WebSocket transport for MCP
//!
//! Provides full-duplex communication over WebSocket, ideal for:
//! - Bidirectional notifications
//! - Long-lived connections
//! - Lower latency than HTTP polling
//! - Server-to-client requests (sampling)
//!
//! # Example
//!
//! ```rust,no_run
//! use tower_mcp::{BoxError, McpRouter, ToolBuilder, CallToolResult};
//! use tower_mcp::transport::websocket::WebSocketTransport;
//! use schemars::JsonSchema;
//! use serde::Deserialize;
//!
//! #[derive(Debug, Deserialize, JsonSchema)]
//! struct Input { value: String }
//!
//! #[tokio::main]
//! async fn main() -> Result<(), BoxError> {
//!     let tool = ToolBuilder::new("echo")
//!         .handler(|i: Input| async move { Ok(CallToolResult::text(i.value)) })
//!         .build();
//!
//!     let router = McpRouter::new()
//!         .server_info("my-server", "1.0.0")
//!         .tool(tool);
//!
//!     let transport = WebSocketTransport::new(router);
//!     transport.serve("127.0.0.1:3000").await?;
//!     Ok(())
//! }
//! ```
//!
//! # Sampling Support
//!
//! The WebSocket transport supports server-to-client requests like sampling.
//! Use [`WebSocketTransport::new`] with [`with_sampling`](WebSocketTransport::with_sampling) to enable:
//!
//! ```rust,no_run
//! use tower_mcp::{BoxError, McpRouter, ToolBuilder, CallToolResult, CreateMessageParams, SamplingMessage};
//! use tower_mcp::extract::{Context, RawArgs};
//! use tower_mcp::transport::websocket::WebSocketTransport;
//!
//! #[tokio::main]
//! async fn main() -> Result<(), BoxError> {
//!     let tool = ToolBuilder::new("ai-tool")
//!         .extractor_handler((), |ctx: Context, RawArgs(_): RawArgs| async move {
//!             // Request LLM completion from client
//!             let params = CreateMessageParams::new(
//!                 vec![SamplingMessage::user("Summarize this...")],
//!                 500,
//!             );
//!             let result = ctx.sample(params).await?;
//!             Ok(CallToolResult::text(format!("{:?}", result.content)))
//!         })
//!         .build();
//!
//!     let router = McpRouter::new()
//!         .server_info("my-server", "1.0.0")
//!         .tool(tool);
//!
//!     let transport = WebSocketTransport::new(router).with_sampling();
//!     transport.serve("127.0.0.1:3000").await?;
//!     Ok(())
//! }
//! ```

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use axum::{
    Router,
    extract::{
        State, WebSocketUpgrade,
        ws::{CloseFrame, Message, WebSocket, close_code},
    },
    response::Response,
    routing::get,
};
use futures::{Sink, SinkExt, Stream, StreamExt};
use tokio::sync::{Mutex, RwLock, watch};
use tokio::task::{Id, JoinSet};

use crate::context::{
    CancellationToken, ChannelClientRequester, ClientRequesterHandle, OutgoingRequest,
    OutgoingRequestReceiver, OutgoingRequestSender, outgoing_request_channel,
};
use crate::error::{Error, Result};
use crate::jsonrpc::JsonRpcService;
use crate::protocol::{
    JsonRpcMessage, JsonRpcNotification, JsonRpcRequest, JsonRpcResponse, JsonRpcResponseMessage,
    McpNotification, RequestId,
};
use crate::router::{InFlightGuard, McpRouter, PeerCancelled, RouterRequest, RouterResponse};
use crate::transport::dispatch::DispatchPanicked;
use crate::transport::pending::{
    AbandonSender, PendingClientRequests, abandon_channel, cancelled_notification_json,
};
use crate::transport::service::{
    CatchError, InjectAnnotations, McpBoxService, ServiceFactory, identity_factory,
};
use crate::{ProtocolSupport, ProtocolSupportError};

const CANCEL_GRACE: Duration = Duration::from_millis(500);
const OUTGOING_REQUEST_CAPACITY: usize = 32;
const MAX_INITIALIZE_QUEUE_FRAMES: usize = 32;
const MAX_INITIALIZE_QUEUE_BYTES: usize = 4 * 1024 * 1024;

struct CancelConnectionOnDrop<'a>(&'a CancellationToken);

impl Drop for CancelConnectionOnDrop<'_> {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// Session state for WebSocket transport
struct Session {
    id: String,
    router: McpRouter,
    service_factory: ServiceFactory,
    /// Sender to signal the active connection to close (zombie prevention).
    /// Sending `true` tells the current connection to shut down.
    cancel_tx: Mutex<watch::Sender<bool>>,
}

impl Session {
    fn new(router: McpRouter, service_factory: ServiceFactory) -> Self {
        let (cancel_tx, _) = watch::channel(false);
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            router,
            service_factory,
            cancel_tx: Mutex::new(cancel_tx),
        }
    }

    /// Create a middleware-wrapped service from this session's router.
    fn make_service(&self) -> McpBoxService {
        (self.service_factory)(self.router.clone())
    }

    /// Get a receiver that will be notified when this connection should close.
    async fn cancel_receiver(&self) -> watch::Receiver<bool> {
        self.cancel_tx.lock().await.subscribe()
    }

    /// Signal the current active connection to close and create a fresh
    /// cancellation channel for the replacement connection.
    async fn replace_connection(&self) -> watch::Receiver<bool> {
        let mut tx = self.cancel_tx.lock().await;
        // Signal the old connection to shut down
        let _ = tx.send(true);
        // Replace with a fresh channel so new subscribers start clean
        let (new_tx, new_rx) = watch::channel(false);
        *tx = new_tx;
        new_rx
    }
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("id", &self.id)
            .field("router", &self.router)
            .finish_non_exhaustive()
    }
}

/// Session store for WebSocket connections
#[derive(Debug, Default)]
struct SessionStore {
    sessions: RwLock<HashMap<String, Arc<Session>>>,
}

impl SessionStore {
    fn new() -> Self {
        Self::default()
    }

    async fn create(
        &self,
        router: McpRouter,
        service_factory: ServiceFactory,
    ) -> (Arc<Session>, watch::Receiver<bool>) {
        let session = Arc::new(Session::new(router, service_factory));
        let cancel_rx = session.cancel_receiver().await;
        let mut sessions = self.sessions.write().await;
        sessions.insert(session.id.clone(), session.clone());
        tracing::debug!(session_id = %session.id, "Created WebSocket session");
        (session, cancel_rx)
    }

    /// Look up an existing session by ID and replace its active connection.
    ///
    /// Signals the previous connection to close and returns a new cancellation
    /// receiver for the replacement connection.
    #[cfg_attr(not(test), allow(dead_code))]
    async fn reconnect(&self, id: &str) -> Option<(Arc<Session>, watch::Receiver<bool>)> {
        let sessions = self.sessions.read().await;
        let session = sessions.get(id)?;
        let cancel_rx = session.replace_connection().await;
        tracing::info!(session_id = %id, "Replaced active WebSocket connection (zombie prevention)");
        Some((session.clone(), cancel_rx))
    }

    async fn remove(&self, id: &str) -> bool {
        let mut sessions = self.sessions.write().await;
        let removed = sessions.remove(id).is_some();
        if removed {
            tracing::debug!(session_id = %id, "Removed WebSocket session");
        }
        removed
    }
}

/// Shared state for WebSocket transport
struct AppState {
    router_template: McpRouter,
    /// Types copied from each upgrade request's extensions into the
    /// per-connection MCP extensions (#1242). Empty by default.
    extension_bridges: Vec<crate::transport::extension_bridge::ExtensionBridge>,
    service_factory: ServiceFactory,
    sessions: SessionStore,
    protocol_support: ProtocolSupport,
    /// Whether sampling is enabled
    sampling_enabled: bool,
    /// Whether the upgrade request's `Origin` is checked (#1464).
    validate_origin: bool,
    /// Non-localhost origins allowed to open a connection, parsed and
    /// normalized at build time. See
    /// [`crate::transport::origin::parse_allowed_origins`].
    allowed_origins: Vec<crate::transport::origin::AllowedOrigin>,
    /// Whether the upgrade request's `Host` is checked.
    validate_host: bool,
    /// Non-localhost hosts accepted when non-empty.
    allowed_hosts: Vec<String>,
}

/// WebSocket transport for MCP servers
///
/// Provides full-duplex communication over WebSocket.
///
/// WebSocket is a tower-mcp custom transport binding, not a standard
/// 2026-07-28 MCP transport. JSON-RPC request bodies remain the source of
/// truth for final per-request metadata. The optional `mcp.version.*`
/// subprotocol is an upgrade-time compatibility hint constrained by this
/// transport's exact [`ProtocolSupport`] allow-list.
///
/// A WebSocket close terminates the connection, and replacing a connection
/// closes the older socket. Final `subscriptions/listen` multiplexing is not
/// implemented on this binding.
///
/// With [`with_sampling`](Self::with_sampling), handlers can directly await
/// `ctx.sample()` or `ctx.elicit_form()`. Requests can run concurrently, and
/// replies can arrive out of order. Client `notifications/cancelled` cancel
/// the named request, and closing the socket cancels all of its requests.
/// Without that option, the connection processes requests one at a time and
/// handles client cancellation and close frames only after the current
/// request finishes.
///
/// In bidirectional mode, the connection's per-request cancellation token
/// takes precedence over a `CancellationToken` injected by middleware or
/// copied from the upgrade request.
pub struct WebSocketTransport {
    router: McpRouter,
    /// Types copied from each upgrade request's extensions into the
    /// per-connection MCP extensions (#1242). Empty by default.
    extension_bridges: Vec<crate::transport::extension_bridge::ExtensionBridge>,
    sampling_enabled: bool,
    service_factory: ServiceFactory,
    protocol_support: ProtocolSupport,
    validate_origin: bool,
    /// Parsed and normalized at [`Self::allowed_origins`] call time; see
    /// [`crate::transport::origin::parse_allowed_origins`].
    allowed_origins: Vec<crate::transport::origin::AllowedOrigin>,
    validate_host: bool,
    allowed_hosts: Vec<String>,
    #[cfg(feature = "oauth")]
    oauth_config: Option<crate::oauth::ProtectedResourceMetadata>,
}

impl WebSocketTransport {
    /// Copy `T` out of each upgrade request's extensions into the
    /// per-connection MCP extensions.
    ///
    /// See [`HttpTransport::bridge_extension`](crate::HttpTransport::bridge_extension).
    /// The value is read once, from the HTTP request that opens the socket,
    /// and is then visible to every request on that connection.
    pub fn bridge_extension<T>(mut self) -> Self
    where
        T: Clone + Send + Sync + 'static,
    {
        self.extension_bridges
            .push(crate::transport::extension_bridge::extension_bridge::<T>());
        self
    }

    /// Create a new WebSocket transport
    pub fn new(router: McpRouter) -> Self {
        Self {
            router,
            extension_bridges: Vec::new(),
            sampling_enabled: false,
            service_factory: identity_factory(),
            protocol_support: ProtocolSupport::default(),
            validate_origin: true,
            allowed_origins: Vec::new(),
            validate_host: true,
            allowed_hosts: Vec::new(),
            #[cfg(feature = "oauth")]
            oauth_config: None,
        }
    }

    /// Disable `Origin` validation on the upgrade request (not recommended).
    ///
    /// Browsers do not apply CORS to WebSocket connections, so without this
    /// check any web page the user visits can connect to a server bound to
    /// localhost. By default, requests without an `Origin` header (non-browser
    /// clients) and localhost origins are accepted, and other origins must be
    /// listed in [`allowed_origins`](Self::allowed_origins).
    pub fn disable_origin_validation(mut self) -> Self {
        self.validate_origin = false;
        self
    }

    /// Set the non-localhost origins allowed to open a connection.
    ///
    /// Matches [`HttpTransport::allowed_origins`](crate::HttpTransport::allowed_origins):
    /// entries are parsed once here into `(scheme, host, port)` and compared
    /// against the same normalized form of the upgrade request's `Origin`
    /// header, so `"https://example.com:443"`, `"https://Example.com"`, and
    /// `"https://example.com/"` are all equivalent to
    /// `"https://example.com"`. `"*"` allows any origin.
    ///
    /// This list is additive: a localhost origin (`localhost`, `127.0.0.1`,
    /// `::1`, any port) is always allowed regardless of this configuration,
    /// as DNS-rebinding protection against a locally bound server. Setting
    /// `allowed_origins` narrows which *non-localhost* origins are accepted;
    /// it does not remove the implicit localhost allowance.
    ///
    /// An entry that is not `"*"` or a bare `scheme://host[:port]` origin (a
    /// path other than `/`, a query, a fragment, userinfo, or a scheme other
    /// than `http`/`https`/`ws`/`wss`) is logged at `warn` and ignored, since
    /// it could never match a real `Origin` header.
    pub fn allowed_origins(mut self, origins: Vec<String>) -> Self {
        self.allowed_origins = crate::transport::origin::parse_allowed_origins(&origins);
        self
    }

    /// Disable `Host` header validation on the upgrade request (not
    /// recommended when binding to a non-loopback interface).
    ///
    /// Matches [`HttpTransport::disable_host_validation`](crate::HttpTransport::disable_host_validation).
    pub fn disable_host_validation(mut self) -> Self {
        self.validate_host = false;
        self
    }

    /// Set allowed hosts for the `Host` header allowlist.
    ///
    /// Matches [`HttpTransport::allowed_hosts`](crate::HttpTransport::allowed_hosts):
    /// each entry is a `host` or `host:port` (e.g. `"api.example.com"`,
    /// `"api.example.com:8443"`), localhost variants are always accepted, and
    /// a missing `Host` header falls back to the request's `:authority`. As
    /// there, an empty list leaves non-localhost hosts accepted, so Host is
    /// only enforced once an allowlist is configured. A rejected upgrade is
    /// answered with `400`.
    pub fn allowed_hosts(mut self, hosts: Vec<String>) -> Self {
        self.allowed_hosts = hosts;
        self
    }

    /// Enable sampling support for this transport.
    ///
    /// When sampling is enabled, tool handlers can use `ctx.sample()` to
    /// request LLM completions from connected clients.
    ///
    /// While `initialize` is running, the transport sends close code 1009
    /// for text messages over 4 MiB delivered by the WebSocket reader. Up to 32 messages totaling
    /// 4 MiB can wait for dispatch. Exceeding the queue limits closes the
    /// connection with code 1013. Responses and cancellations bypass the queue.
    pub fn with_sampling(mut self) -> Self {
        self.sampling_enabled = true;
        self
    }

    /// Set the exact protocol versions this custom binding accepts.
    pub fn protocol_support(mut self, support: ProtocolSupport) -> Self {
        self.protocol_support = support;
        self
    }

    /// Construct and set an exact runtime protocol-version allow-list.
    pub fn protocol_versions<I, V>(
        mut self,
        versions: I,
    ) -> std::result::Result<Self, ProtocolSupportError>
    where
        I: IntoIterator<Item = V>,
        V: Into<String>,
    {
        self.protocol_support = ProtocolSupport::try_new(versions)?;
        Ok(self)
    }

    /// Configure OAuth 2.1 Protected Resource Metadata for this transport.
    ///
    /// When set, adds a `GET` endpoint at the resource's path-aware RFC 9728
    /// well-known location. This method only serves metadata; prefer
    /// [`Self::into_oauth_router`] for a complete protected setup.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use tower_mcp::oauth::ProtectedResourceMetadata;
    /// use tower_mcp::transport::websocket::WebSocketTransport;
    /// use tower_mcp::McpRouter;
    ///
    /// let metadata = ProtectedResourceMetadata::new("https://mcp.example.com")
    ///     .authorization_server("https://auth.example.com")
    ///     .scope("mcp:read");
    ///
    /// let router = McpRouter::new().server_info("my-server", "1.0.0");
    /// let transport = WebSocketTransport::new(router).oauth(metadata);
    /// ```
    #[cfg(feature = "oauth")]
    pub fn oauth(mut self, metadata: crate::oauth::ProtectedResourceMetadata) -> Self {
        self.oauth_config = Some(metadata);
        self
    }

    /// Build a fully protected OAuth WebSocket resource-server router.
    ///
    /// This validates and serves Protected Resource Metadata, authenticates
    /// WebSocket upgrades, enforces the canonical resource audience, and
    /// installs fail-closed per-operation scope checks.
    #[cfg(feature = "oauth")]
    pub fn into_oauth_router<V>(
        self,
        validator: V,
        metadata: crate::oauth::ProtectedResourceMetadata,
        policy: crate::oauth::ScopePolicy,
    ) -> std::result::Result<Router, crate::oauth::ProtectedResourceMetadataError>
    where
        V: crate::oauth::TokenValidator,
    {
        metadata.validate()?;
        let oauth_layer =
            crate::oauth::OAuthLayer::new(validator, metadata.clone()).scope_policy(policy.clone());
        let router = self
            .layer(crate::oauth::ScopeEnforcementLayer::new(policy))
            .oauth(metadata)
            .into_router();
        Ok(router.layer(oauth_layer))
    }

    /// Build a path-mounted, fully protected OAuth WebSocket router.
    #[cfg(feature = "oauth")]
    pub fn into_oauth_router_at<V>(
        self,
        path: &str,
        validator: V,
        metadata: crate::oauth::ProtectedResourceMetadata,
        policy: crate::oauth::ScopePolicy,
    ) -> std::result::Result<Router, crate::oauth::ProtectedResourceMetadataError>
    where
        V: crate::oauth::TokenValidator,
    {
        metadata.validate()?;
        let oauth_layer =
            crate::oauth::OAuthLayer::new(validator, metadata.clone()).scope_policy(policy.clone());
        let router = self
            .layer(crate::oauth::ScopeEnforcementLayer::new(policy))
            .oauth(metadata)
            .into_router_at(path);
        Ok(router.layer(oauth_layer))
    }

    /// Apply a tower middleware layer to MCP request processing.
    ///
    /// The layer is applied to the [`McpRouter`] service within each session,
    /// wrapping the `Service<RouterRequest>` pipeline. This allows middleware
    /// like timeouts, rate limiting, or custom instrumentation to be applied
    /// at the MCP request level.
    ///
    /// Middleware errors are automatically converted into JSON-RPC error
    /// responses, so the transport's error handling remains unchanged.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use std::time::Duration;
    /// use tower::ServiceBuilder;
    /// use tower::timeout::TimeoutLayer;
    /// use tower_mcp::McpRouter;
    /// use tower_mcp::transport::websocket::WebSocketTransport;
    ///
    /// let router = McpRouter::new().server_info("my-server", "1.0.0");
    /// let transport = WebSocketTransport::new(router)
    ///     .layer(
    ///         ServiceBuilder::new()
    ///             .layer(TimeoutLayer::new(Duration::from_secs(30)))
    ///             .concurrency_limit(10)
    ///             .into_inner(),
    ///     );
    /// ```
    pub fn layer<L>(mut self, layer: L) -> Self
    where
        L: tower::Layer<McpRouter> + Send + Sync + 'static,
        L::Service:
            tower::Service<RouterRequest, Response = RouterResponse> + Clone + Send + 'static,
        <L::Service as tower::Service<RouterRequest>>::Error: std::fmt::Display + Send,
        <L::Service as tower::Service<RouterRequest>>::Future: Send,
    {
        self.service_factory = Arc::new(move |router: McpRouter| {
            let annotations = router.tool_annotations_map();
            let wrapped = layer.layer(router);
            tower::util::BoxCloneService::new(InjectAnnotations::new(
                CatchError::new(wrapped),
                annotations,
            ))
        });
        self
    }

    /// Build the axum router for this transport
    pub fn into_router(self) -> Router {
        #[cfg(feature = "oauth")]
        let oauth_config = self.oauth_config;

        let state = Arc::new(AppState {
            router_template: self.router,
            extension_bridges: self.extension_bridges,
            service_factory: self.service_factory,
            sessions: SessionStore::new(),
            protocol_support: self.protocol_support,
            sampling_enabled: self.sampling_enabled,
            validate_origin: self.validate_origin,
            allowed_origins: self.allowed_origins,
            validate_host: self.validate_host,
            allowed_hosts: self.allowed_hosts,
        });

        let router = Router::new()
            .route("/", get(handle_websocket))
            .with_state(state);

        #[cfg(feature = "oauth")]
        let router = add_oauth_route(router, "", oauth_config.as_ref());

        router
    }

    /// Build an axum router mounted at a specific path
    pub fn into_router_at(self, path: &str) -> Router {
        #[cfg(feature = "oauth")]
        let oauth_config = self.oauth_config;

        let state = Arc::new(AppState {
            router_template: self.router,
            extension_bridges: self.extension_bridges,
            service_factory: self.service_factory,
            sessions: SessionStore::new(),
            protocol_support: self.protocol_support,
            sampling_enabled: self.sampling_enabled,
            validate_origin: self.validate_origin,
            allowed_origins: self.allowed_origins,
            validate_host: self.validate_host,
            allowed_hosts: self.allowed_hosts,
        });

        let ws_router = Router::new()
            .route("/", get(handle_websocket))
            .with_state(state);

        let router = Router::new().nest(path, ws_router);

        #[cfg(feature = "oauth")]
        let router = add_oauth_route(router, path, oauth_config.as_ref());

        router
    }

    /// Serve the transport on the given address, forever.
    ///
    /// This future never resolves on its own. Use
    /// [`serve_with_shutdown`](Self::serve_with_shutdown) in any process that
    /// has to stop the server without exiting.
    pub async fn serve(self, addr: &str) -> Result<()> {
        self.serve_with_shutdown(addr, std::future::pending::<()>())
            .await
    }

    /// Serve the transport on the given address until `signal` resolves.
    ///
    /// The signal has the same shape as
    /// `axum::serve(..).with_graceful_shutdown(..)`, because that is what it
    /// drives: once it resolves the listener stops accepting and this future
    /// returns. Binding still happens up front, so a bind error is reported
    /// before the signal is ever awaited.
    ///
    /// # Open sockets are not part of the shutdown
    ///
    /// This transport has no equivalent of
    /// [`HttpTransport::drain_timeout`](crate::HttpTransport::drain_timeout),
    /// because there is nothing here for a bound to cut short. A WebSocket
    /// leaves the connection axum is tracking the moment it is upgraded, and
    /// runs from then on in a task of its own. Shutting down therefore
    /// neither waits for open sockets nor closes them: it stops new clients
    /// getting in and hands control back, and the sockets already up live
    /// until their clients hang up or the process exits.
    ///
    /// A server that has to close them itself should keep its own record of
    /// live connections, as it would for any other broadcast.
    ///
    /// ```rust,no_run
    /// use tower_mcp::{McpRouter, WebSocketTransport};
    ///
    /// # async fn example() -> Result<(), tower_mcp::BoxError> {
    /// WebSocketTransport::new(McpRouter::new())
    ///     .serve_with_shutdown("127.0.0.1:3000", async {
    ///         tokio::signal::ctrl_c().await.ok();
    ///     })
    ///     .await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn serve_with_shutdown<F>(self, addr: &str, signal: F) -> Result<()>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let listener = tokio::net::TcpListener::bind(addr)
            .await
            .map_err(|e| Error::Transport(format!("Failed to bind to {}: {}", addr, e)))?;

        tracing::info!("MCP WebSocket transport listening on {}", addr);

        let router = self.into_router();
        crate::transport::graceful::serve_with_shutdown(listener, router, signal, None).await
    }
}

/// Add the OAuth Protected Resource Metadata well-known route if configured.
#[cfg(feature = "oauth")]
fn add_oauth_route(
    router: Router,
    _base_path: &str,
    metadata: Option<&crate::oauth::ProtectedResourceMetadata>,
) -> Router {
    if let Some(metadata) = metadata {
        let metadata = metadata.clone();
        let well_known_path =
            crate::oauth::ProtectedResourceMetadata::well_known_path_for_resource(
                &metadata.resource,
            )
            .unwrap_or_else(|_| {
                crate::oauth::ProtectedResourceMetadata::well_known_path().to_string()
            });
        router.route(
            &well_known_path,
            get(move || {
                let m = metadata.clone();
                async move { axum::Json(m) }
            }),
        )
    } else {
        router
    }
}

/// Parsed MCP WebSocket subprotocols from `Sec-WebSocket-Protocol` header.
///
/// Per SEP-1288, clients send `mcp.auth.{token}` and `mcp.version.{version}`
/// as WebSocket subprotocols for authentication and version negotiation.
#[derive(Debug, Default)]
struct McpSubprotocols {
    /// Authentication token extracted from `mcp.auth.{token}` subprotocol.
    auth_token: Option<String>,
    /// Protocol version extracted from `mcp.version.{version}` subprotocol.
    protocol_version: Option<String>,
    /// All matched subprotocol strings to echo back in the upgrade response.
    selected: Vec<String>,
}

/// Parse MCP subprotocols from the `Sec-WebSocket-Protocol` header.
///
/// Returns the parsed subprotocols and the negotiated protocol version (if valid).
fn parse_mcp_subprotocols(
    headers: &axum::http::HeaderMap,
    protocol_support: &ProtocolSupport,
) -> McpSubprotocols {
    let mut result = McpSubprotocols::default();

    let Some(header) = headers.get("sec-websocket-protocol") else {
        return result;
    };
    let Ok(header_str) = header.to_str() else {
        return result;
    };

    for protocol in header_str.split(',').map(|s| s.trim()) {
        if let Some(token) = protocol.strip_prefix("mcp.auth.") {
            if !token.is_empty() {
                result.auth_token = Some(token.to_string());
                result.selected.push(protocol.to_string());
            }
        } else if let Some(version) = protocol.strip_prefix("mcp.version.") {
            if protocol_support.contains(version) {
                result.protocol_version = Some(version.to_string());
                result.selected.push(protocol.to_string());
            } else {
                tracing::warn!(version = %version, "Unsupported MCP protocol version in subprotocol");
            }
        }
    }

    result
}

/// Handle WebSocket upgrade.
///
/// Uses a raw `Request` extractor and performs the WebSocket upgrade manually
/// so we can access HTTP request extensions (e.g., `TokenClaims` from OAuth
/// middleware) and parse MCP subprotocols before upgrading.
async fn handle_websocket(
    State(state): State<Arc<AppState>>,
    request: axum::extract::Request,
) -> Response {
    use axum::extract::FromRequestParts;
    use axum::response::IntoResponse;

    let (mut parts, _body) = request.into_parts();

    // Browsers do not apply CORS to WebSocket connections: reject a foreign
    // origin before upgrading (#1464).
    if let Some(rejection) = crate::transport::origin::validate_origin(
        &parts.headers,
        state.validate_origin,
        &state.allowed_origins,
    ) {
        return rejection;
    }

    // DNS-rebinding defense alongside Origin, with the same policy as
    // `HttpTransport`.
    if let Some(rejection) = crate::transport::origin::validate_host(
        &parts.headers,
        &parts.uri,
        state.validate_host,
        &state.allowed_hosts,
    ) {
        return rejection;
    }

    // Parse MCP subprotocols (mcp.auth.*, mcp.version.*) from Sec-WebSocket-Protocol
    let subprotocols = parse_mcp_subprotocols(&parts.headers, &state.protocol_support);
    if let Some(ref version) = subprotocols.protocol_version {
        tracing::debug!(version = %version, "Client requested MCP protocol version via subprotocol");
    }

    // Bridge TokenClaims from HTTP extensions to MCP extensions
    #[allow(unused_mut)]
    let mut mcp_extensions = crate::router::Extensions::new();
    #[cfg(feature = "oauth")]
    {
        if let Some(claims) = parts.extensions.get::<crate::oauth::token::TokenClaims>() {
            mcp_extensions.insert(claims.clone());
        }
    }
    crate::transport::extension_bridge::apply_extension_bridges(
        &state.extension_bridges,
        &parts.extensions,
        &mut mcp_extensions,
    );

    // Store subprotocol auth token in extensions for downstream use
    if let Some(ref token) = subprotocols.auth_token {
        mcp_extensions.insert(WebSocketAuthToken(token.clone()));
    }
    if let Some(ref version) = subprotocols.protocol_version
        && let Ok(revision) = version.parse::<crate::inspection::McpProtocolRevision>()
    {
        mcp_extensions.insert(revision);
    }

    // Perform the WebSocket upgrade from request parts
    let ws: WebSocketUpgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(ws) => ws,
        Err(e) => return e.into_response(),
    };

    // Echo back the matched subprotocols in the upgrade response
    let ws = if !subprotocols.selected.is_empty() {
        ws.protocols(subprotocols.selected)
    } else {
        ws
    };

    ws.on_upgrade(move |socket| handle_socket(socket, state, mcp_extensions))
}

/// Auth token extracted from the `mcp.auth.{token}` WebSocket subprotocol.
///
/// This is inserted into the MCP extensions map and can be accessed by
/// middleware or tool handlers via `Extensions::get::<WebSocketAuthToken>()`.
#[derive(Debug, Clone)]
pub struct WebSocketAuthToken(pub String);

/// Handle an individual WebSocket connection
async fn handle_socket(
    socket: WebSocket,
    state: Arc<AppState>,
    mcp_extensions: crate::router::Extensions,
) {
    // Use with_fresh_session() to ensure each session has its own state
    let (session, cancel_rx) = state
        .sessions
        .create(
            state.router_template.with_fresh_session(),
            state.service_factory.clone(),
        )
        .await;
    let session_id = session.id.clone();
    let protocol_support = state.protocol_support.clone();

    tracing::info!(session_id = %session_id, "WebSocket connection established");

    if state.sampling_enabled {
        handle_socket_bidirectional(
            socket.split(),
            session,
            &session_id,
            mcp_extensions,
            protocol_support,
            cancel_rx,
        )
        .await;
    } else {
        handle_socket_simple(
            socket,
            session,
            &session_id,
            mcp_extensions,
            protocol_support,
            cancel_rx,
        )
        .await;
    }

    // Cleanup session
    state.sessions.remove(&session_id).await;
    tracing::info!(session_id = %session_id, "WebSocket connection closed");
}

/// Handle WebSocket connection without sampling (simple mode)
async fn handle_socket_simple(
    socket: WebSocket,
    session: Arc<Session>,
    session_id: &str,
    mcp_extensions: crate::router::Extensions,
    protocol_support: ProtocolSupport,
    mut cancel_rx: watch::Receiver<bool>,
) {
    let mut service = JsonRpcService::new(session.make_service())
        .with_extensions(mcp_extensions)
        .protocol_support(protocol_support);
    let (mut sender, mut receiver) = socket.split();

    // Process incoming messages, also watching for cancellation (zombie prevention)
    loop {
        let msg = tokio::select! {
            msg = receiver.next() => {
                match msg {
                    Some(msg) => msg,
                    None => break,
                }
            }
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    tracing::info!(session_id = %session_id, "Connection superseded by new connection, closing");
                    let _ = sender.send(Message::Close(Some(axum::extract::ws::CloseFrame {
                        code: 1000,
                        reason: "Connection replaced by newer WebSocket connection".into(),
                    }))).await;
                    break;
                }
                continue;
            }
        };
        let msg = match msg {
            Ok(m) => m,
            Err(e) => {
                tracing::error!(error = %e, "WebSocket receive error");
                break;
            }
        };

        match msg {
            Message::Text(text) => {
                // A peer whose runtime prefixes its output with a UTF-8 BOM
                // writes one into its text frames too; the crate's own
                // websocket client already strips one on receive (#1303,
                // `client/websocket.rs`), so the server side must too (#1335).
                let text = crate::framing::clean_input_line(&text);
                match process_message(&mut service, &session.router, text).await {
                    Ok(Some(response)) => {
                        let response_json = match serde_json::to_string(&response) {
                            Ok(json) => json,
                            Err(e) => {
                                tracing::error!(error = %e, "Failed to serialize response");
                                continue;
                            }
                        };

                        if let Err(e) = sender.send(Message::Text(response_json.into())).await {
                            tracing::error!(error = %e, "Failed to send response");
                            break;
                        }
                    }
                    Ok(None) => {
                        // Notification, no response needed
                    }
                    Err(e) => {
                        tracing::error!(error = %e, "Error processing message");
                        let error_response = JsonRpcResponse::error(
                            None,
                            session.router.transport_internal_error(&e),
                        );
                        if let Ok(json) = serde_json::to_string(&error_response) {
                            let _ = sender.send(Message::Text(json.into())).await;
                        }
                    }
                }
            }
            Message::Binary(_) => {
                // MCP spec (SEP-1288) requires text frames only.
                // Binary frames MUST result in close code 1003 (Unsupported Data).
                tracing::warn!(session_id = %session_id, "Received binary frame, closing with 1003");
                let _ = sender
                    .send(Message::Close(Some(axum::extract::ws::CloseFrame {
                        code: 1003,
                        reason: "Binary frames are not supported by MCP".into(),
                    })))
                    .await;
                break;
            }
            Message::Ping(data) => {
                if let Err(e) = sender.send(Message::Pong(data)).await {
                    tracing::error!(error = %e, "Failed to send pong");
                    break;
                }
            }
            Message::Pong(_) => {
                // Ignore pongs
            }
            Message::Close(_) => {
                tracing::info!(session_id = %session_id, "WebSocket close received");
                break;
            }
        }
    }
}

/// Handle WebSocket connection with sampling support (bidirectional mode)
async fn handle_socket_bidirectional<S, R, E>(
    (mut sender, mut receiver): (S, R),
    session: Arc<Session>,
    session_id: &str,
    mcp_extensions: crate::router::Extensions,
    protocol_support: ProtocolSupport,
    mut cancel_rx: watch::Receiver<bool>,
) where
    S: Sink<Message> + Unpin,
    S::Error: std::fmt::Display,
    R: Stream<Item = std::result::Result<Message, E>> + Unpin,
    E: std::fmt::Display,
{
    // Create channels for outgoing requests
    let (request_tx, mut request_rx): (OutgoingRequestSender, OutgoingRequestReceiver) =
        outgoing_request_channel(OUTGOING_REQUEST_CAPACITY);

    // Create client requester for the router
    let client_requester: ClientRequesterHandle = Arc::new(ChannelClientRequester::new(request_tx));

    let connection = CancellationToken::new();
    let router = session
        .router
        .clone()
        .with_client_requester(client_requester)
        .with_own_in_flight();
    let service = JsonRpcService::new((session.service_factory)(router.clone()))
        .with_extensions(mcp_extensions)
        .protocol_support(protocol_support)
        .with_connection_cancellation(connection.clone());

    // Track pending outgoing requests, and the ids of those whose waiter
    // gave up so the client can be told (#1705).
    let pending_requests = PendingClientRequests::new();
    let (abandon_tx, mut abandon_rx) = abandon_channel();
    // However the connection ends, release every handler waiting on the
    // client.
    let _release_pending = pending_requests.clear_on_drop();

    let mut in_flight = JoinSet::new();
    let mut request_ids = HashMap::new();
    let _cancel_on_drop = CancelConnectionOnDrop(&connection);
    let mut queued = VecDeque::<(Incoming, usize)>::new();
    let mut queued_bytes = 0;
    let mut initializing = None;

    let close = 'socket: loop {
        // An initialize frame changes both the session phase and the revision
        // used to inspect later frames. Earlier tasks can keep running. Resume
        // admitting later frames in receive order after initialize's response,
        // while still accepting replies and cancels.
        while initializing.is_none() {
            let Some((input, bytes)) = queued.pop_front() else {
                break;
            };
            queued_bytes -= bytes;
            match input {
                Incoming::Notification(parsed, notification) => {
                    handle_notification(&parsed, notification, &service, &router);
                }
                Incoming::Rejected(response) => {
                    if let Err(error) = send_response(&mut sender, &response).await {
                        tracing::error!(%error, "Failed to send WebSocket response");
                        break 'socket None;
                    }
                }
                Incoming::Request(request) => {
                    let initializes = request.initializes;
                    match request.dispatch(&service, &mut in_flight) {
                        Dispatch::Spawned { task, request_id } => {
                            request_ids.insert(task, request_id);
                            if initializes {
                                initializing = Some(task);
                            }
                        }
                        Dispatch::Rejected(response) => {
                            if let Err(error) = send_response(&mut sender, &response).await {
                                tracing::error!(%error, "Failed to send WebSocket response");
                                break 'socket None;
                            }
                        }
                    }
                }
            }
        }

        tokio::select! {
            // Handle incoming messages from client
            msg = receiver.next() => {
                let msg = match msg {
                    Some(Ok(m)) => m,
                    Some(Err(e)) => {
                        tracing::error!(error = %e, "WebSocket receive error");
                        break None;
                    }
                    None => break None,
                };

                match msg {
                    Message::Text(text) => {
                        // See the matching comment in `handle_socket_simple`
                        // (#1303, #1335): both server loops must strip a
                        // leading BOM the way the crate's own client does.
                        let bytes = text.len();
                        if initializing.is_some() && bytes > MAX_INITIALIZE_QUEUE_BYTES {
                            tracing::warn!(%session_id, "WebSocket message exceeds size limit during initialize");
                            break Some(Message::Close(Some(CloseFrame {
                                code: close_code::SIZE,
                                reason: "Message too large during initialize".into(),
                            })));
                        }
                        let text = crate::framing::clean_input_line(&text);
                        let can_queue = initializing.is_none()
                            || initialize_queue_has_capacity(queued.len(), queued_bytes, bytes);
                        match handle_incoming_message(
                            text, &service, &router, &pending_requests, &connection, can_queue,
                        ) {
                            Ok(Some(input)) => {
                                queued.push_back((input, bytes));
                                queued_bytes += bytes;
                            }
                            Ok(None) => {}
                            Err(InitializeQueueFull) => {
                                tracing::warn!(%session_id, "WebSocket initialize queue limit reached");
                                break Some(Message::Close(Some(CloseFrame {
                                    code: close_code::AGAIN,
                                    reason: "Initialize queue limit reached".into(),
                                })));
                            }
                        }
                    }
                    Message::Binary(_) => {
                        // MCP spec (SEP-1288) requires text frames only.
                        // Binary frames MUST result in close code 1003 (Unsupported Data).
                        tracing::warn!(%session_id, "Received binary frame, closing with 1003");
                        break Some(Message::Close(Some(axum::extract::ws::CloseFrame {
                            code: 1003,
                            reason: "Binary frames are not supported by MCP".into(),
                        })));
                    }
                    Message::Ping(data) => {
                        if let Err(e) = sender.send(Message::Pong(data)).await {
                            tracing::error!(error = %e, "Failed to send pong");
                            break None;
                        }
                    }
                    Message::Pong(_) => {}
                    Message::Close(_) => {
                        tracing::info!(%session_id, "WebSocket close received");
                        break None;
                    }
                }
            }

            // Handle outgoing requests to send to client
            Some(outgoing) = request_rx.recv() => {
                let result = send_outgoing_request(
                    outgoing,
                    &pending_requests,
                    abandon_tx.clone(),
                    &mut sender,
                ).await;
                // The socket cannot be written; stop rather than keep
                // writing (or cancelling) on a broken connection.
                if let Err(e) = result {
                    tracing::error!(error = %e, "Error sending outgoing request");
                    break None;
                }
            }

            // Cancel server-to-client requests whose waiter gave up. Drained
            // on this loop, which also writes the requests, so a
            // cancellation never overtakes its request.
            Some(id) = abandon_rx.recv() => {
                if let Some(json) = cancelled_notification_json(&id)
                    && let Err(e) = sender.send(Message::Text(json.into())).await
                {
                    tracing::error!(error = %e, "Failed to send notifications/cancelled");
                    break None;
                }
            }

            Some(result) = in_flight.join_next_with_id(), if !in_flight.is_empty() => {
                let task = match &result {
                    Ok((task, _)) => *task,
                    Err(error) => error.id(),
                };
                let request_id = request_ids.remove(&task).flatten();
                if initializing == Some(task) {
                    initializing = None;
                }
                let response = match result {
                    Ok((_, result)) => result.map_err(|error| {
                        tracing::error!(%error, "Error processing message");
                        router.transport_internal_error(&error)
                    }),
                    Err(error) => {
                        tracing::error!(%error, "Request dispatch task failed");
                        if !error.is_panic() {
                            continue;
                        }
                        Err(router.transport_internal_error(&DispatchPanicked))
                    }
                };
                let response = response.unwrap_or_else(|error| {
                    Some(JsonRpcResponseMessage::Single(JsonRpcResponse::error(request_id, error)))
                });
                if let Some(response) = response
                    && let Err(error) = send_response(&mut sender, &response).await
                {
                    tracing::error!(%error, "Failed to send WebSocket response");
                    break None;
                }
            }

            // Handle cancellation (zombie prevention)
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    tracing::info!(%session_id, "Connection superseded by new connection, closing");
                    break Some(Message::Close(Some(axum::extract::ws::CloseFrame {
                        code: 1000,
                        reason: "Connection replaced by newer WebSocket connection".into(),
                    })));
                }
            }
        }
    };

    connection.cancel();
    drop(request_rx);
    pending_requests.clear();
    drop(queued);

    let close_socket = async move {
        if let Some(close) = close {
            let _ = sender.send(close).await;
        }
        drop(sender);
        drop(receiver);
    };
    let drain = async {
        while let Some(result) = in_flight.join_next().await {
            match result {
                Ok(Err(error)) => tracing::error!(%error, "Error processing message"),
                Err(error) => tracing::error!(%error, "Request dispatch task failed"),
                Ok(Ok(_)) => {}
            }
        }
    };
    if tokio::time::timeout(CANCEL_GRACE, async { tokio::join!(close_socket, drain) })
        .await
        .is_err()
    {
        in_flight.shutdown().await;
    }
}

fn initialize_queue_has_capacity(frames: usize, queued_bytes: usize, bytes: usize) -> bool {
    frames < MAX_INITIALIZE_QUEUE_FRAMES
        && queued_bytes.saturating_add(bytes) <= MAX_INITIALIZE_QUEUE_BYTES
}

/// Serialize `value` and send it as one text frame.
async fn send_response<S>(sender: &mut S, value: &impl serde::Serialize) -> Result<()>
where
    S: futures::Sink<Message> + Unpin,
    S::Error: std::fmt::Display,
{
    let text = serde_json::to_string(value)
        .map_err(|error| Error::Transport(format!("Failed to serialize response: {error}")))?;
    sender
        .send(Message::Text(text.into()))
        .await
        .map_err(|error| Error::Transport(format!("Failed to send response: {error}")))
}

/// The id to answer with if dispatch fails after `message` already
/// parsed successfully. A batch has no single id to correlate against,
/// matching what `call_message` itself does for its own within-batch errors
/// (see the `Err(Error::JsonRpc(error))` arm in `JsonRpcService::call_message`).
///
/// This is the typed half of the same question
/// [`crate::framing::correlating_id`] answers for a frame that has not been
/// typed yet, which is where a rejection before parsing has to read the id
/// from (#1372). The two agree, including that a batch resolves to `None`.
fn correlating_id(message: &JsonRpcMessage) -> Option<RequestId> {
    match message {
        JsonRpcMessage::Single(req) => Some(req.id.clone()),
        _ => None,
    }
}

enum Incoming {
    Notification(serde_json::Value, Option<JsonRpcNotification>),
    Request(IncomingRequest),
    Rejected(JsonRpcResponse),
}

enum Dispatch {
    Spawned {
        task: Id,
        request_id: Option<RequestId>,
    },
    Rejected(JsonRpcResponse),
}

struct IncomingRequest {
    parsed: serde_json::Value,
    message: Option<JsonRpcMessage>,
    initializes: bool,
    cancellations: HashMap<RequestId, PeerCancelled>,
    guards: Vec<InFlightGuard>,
}

impl IncomingRequest {
    fn new(
        parsed: serde_json::Value,
        message: Option<JsonRpcMessage>,
        router: &McpRouter,
        connection: &CancellationToken,
    ) -> Self {
        let members = match &message {
            Some(JsonRpcMessage::Single(request)) => std::slice::from_ref(request),
            Some(JsonRpcMessage::Batch(requests)) => requests.as_slice(),
            _ => &[],
        };
        let mut initializes = false;
        let mut cancellations = HashMap::new();
        let mut guards = Vec::new();
        for request in members {
            if request.method == "initialize" {
                initializes = true;
            } else {
                cancellations.entry(request.id.clone()).or_insert_with(|| {
                    let (peer, guard) = router.admit_request(request.id.clone(), connection);
                    guards.push(guard);
                    peer
                });
            }
        }
        Self {
            parsed,
            message,
            initializes,
            cancellations,
            guards,
        }
    }

    /// Spawn a validated request, or return the reply for a rejected frame.
    fn dispatch(
        self,
        service: &JsonRpcService<McpBoxService>,
        in_flight: &mut JoinSet<Result<Option<JsonRpcResponseMessage>>>,
    ) -> Dispatch {
        if let Err(error) = service.inspect_incoming_value(
            &self.parsed,
            crate::inspection::McpDirection::ClientToServer,
        ) {
            return Dispatch::Rejected(JsonRpcResponse::error(
                crate::framing::error_response_id(&self.parsed, &error),
                error,
            ));
        }

        // An untagged enum's serde error exposes the Rust type name (#1272).
        let Some(message) = self.message else {
            return Dispatch::Rejected(crate::transport::stdio::parse_error_response(
                "not a valid JSON-RPC request",
            ));
        };

        let request_id = correlating_id(&message);
        let mut service = service.clone().with_admitted_requests(self.cancellations);
        let guards = self.guards;
        let task = in_flight
            .spawn(async move {
                let _guards = guards;
                service.call_message_answerable(message).await
            })
            .id();
        Dispatch::Spawned { task, request_id }
    }
}

#[derive(Debug)]
struct InitializeQueueFull;

/// Read only the envelope keys needed for the immediate receive path.
#[derive(Default)]
struct ImmediateEnvelope<'a> {
    id: Option<&'a serde_json::value::RawValue>,
    method: Option<&'a serde_json::value::RawValue>,
    result: Option<&'a serde_json::value::RawValue>,
    error: Option<&'a serde_json::value::RawValue>,
}

impl<'de> serde::Deserialize<'de> for ImmediateEnvelope<'de> {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(field_identifier, rename_all = "lowercase")]
        enum Field {
            Id,
            Method,
            Result,
            Error,
            #[serde(other)]
            Other,
        }

        struct EnvelopeVisitor;

        impl<'de> serde::de::Visitor<'de> for EnvelopeVisitor {
            type Value = ImmediateEnvelope<'de>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a JSON-RPC envelope object")
            }

            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                mut fields: M,
            ) -> std::result::Result<Self::Value, M::Error> {
                let mut envelope = ImmediateEnvelope::default();
                while let Some(field) = fields.next_key()? {
                    let value = match field {
                        Field::Id => &mut envelope.id,
                        Field::Method => &mut envelope.method,
                        Field::Result => &mut envelope.result,
                        Field::Error => &mut envelope.error,
                        Field::Other => {
                            fields.next_value::<serde::de::IgnoredAny>()?;
                            continue;
                        }
                    };
                    // Match Value's last-value behavior, including null.
                    *value = Some(fields.next_value()?);
                }
                Ok(envelope)
            }
        }

        deserializer.deserialize_map(EnvelopeVisitor)
    }
}

fn can_handle_immediately(text: &str) -> bool {
    let Ok(envelope) = serde_json::from_str::<ImmediateEnvelope<'_>>(text) else {
        return false;
    };
    if envelope.id.is_some() {
        return envelope.method.is_none()
            && (envelope.result.is_some() || envelope.error.is_some());
    }
    const CANCEL_METHOD: &str = "notifications/cancelled";
    envelope.method.is_some_and(|method| {
        let token = method.get();
        // Each ASCII character could be a six-byte Unicode escape. Longer
        // tokens cannot name this method, so reject them without allocating.
        token.len() <= 2 + 6 * CANCEL_METHOD.len()
            && serde_json::from_str::<String>(token).is_ok_and(|name| name == CANCEL_METHOD)
    })
}

/// Handle replies and cancellation as soon as they arrive. Requests and other
/// notifications can wait behind an initialize frame that changes their revision.
fn handle_incoming_message(
    text: &str,
    service: &JsonRpcService<McpBoxService>,
    router: &McpRouter,
    pending_requests: &PendingClientRequests,
    connection: &CancellationToken,
    can_queue: bool,
) -> std::result::Result<Option<Incoming>, InitializeQueueFull> {
    if !can_queue && !can_handle_immediately(text) {
        return Err(InitializeQueueFull);
    }
    let parsed: serde_json::Value = match serde_json::from_str(text) {
        Ok(parsed) => parsed,
        Err(error) if can_queue => {
            return Ok(Some(Incoming::Rejected(
                crate::transport::stdio::parse_error_response(format!("Invalid JSON: {error}")),
            )));
        }
        Err(_) => return Err(InitializeQueueFull),
    };
    use crate::framing::FrameClass;
    match crate::framing::classify_frame(&parsed) {
        FrameClass::Response => handle_response(&parsed, pending_requests),
        FrameClass::Notification
            if parsed.get("method").and_then(|m| m.as_str()) == Some("notifications/cancelled") =>
        {
            let notification = serde_json::from_str::<JsonRpcNotification>(text).ok();
            handle_notification(&parsed, notification, service, router);
        }
        _ if !can_queue => return Err(InitializeQueueFull),
        FrameClass::Notification => {
            let notification = serde_json::from_str(text).ok();
            return Ok(Some(Incoming::Notification(parsed, notification)));
        }
        FrameClass::Request => {
            let message = serde_json::from_str(text).ok();
            return Ok(Some(Incoming::Request(IncomingRequest::new(
                parsed, message, router, connection,
            ))));
        }
    }
    Ok(None)
}

fn handle_notification(
    parsed: &serde_json::Value,
    notification: Option<JsonRpcNotification>,
    service: &JsonRpcService<McpBoxService>,
    router: &McpRouter,
) {
    if let Err(error) =
        service.inspect_incoming_value(parsed, crate::inspection::McpDirection::ClientToServer)
    {
        tracing::debug!(
            method = parsed.get("method").and_then(|m| m.as_str()),
            %error,
            "rejected an invalid notification"
        );
        return;
    }
    if let Some(notification) = notification {
        match McpNotification::from_jsonrpc(&notification) {
            Ok(notification) => router.handle_notification(notification),
            Err(error) => tracing::error!(%error, "Error handling incoming notification"),
        }
    }
}

/// Handle a response to one of our pending requests
fn handle_response(parsed: &serde_json::Value, pending_requests: &PendingClientRequests) {
    let id = match parsed.get("id") {
        Some(id) => {
            let Some(id) = RequestId::from_json(id) else {
                tracing::warn!("Response has invalid id type");
                return;
            };
            id
        }
        None => {
            tracing::warn!("Response missing id field");
            return;
        }
    };

    let result = if let Some(error) = parsed.get("error") {
        let code = error.get("code").and_then(|c| c.as_i64()).unwrap_or(-1);
        let message = error
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("Unknown error");
        Err(Error::Internal(format!(
            "Client error ({}): {}",
            code, message
        )))
    } else if let Some(result) = parsed.get("result") {
        Ok(result.clone())
    } else {
        Err(Error::Internal(
            "Response has neither result nor error".to_string(),
        ))
    };

    pending_requests.complete(&id, result).log_undelivered(&id);
}

/// Send an outgoing request to the client.
///
/// Returns an error only when the socket cannot be written, in which case the
/// request has been failed and the caller must stop using the connection.
async fn send_outgoing_request<S>(
    outgoing: OutgoingRequest,
    pending_requests: &PendingClientRequests,
    abandon_tx: AbandonSender,
    sender: &mut S,
) -> Result<()>
where
    S: futures::Sink<Message> + Unpin,
    S::Error: std::fmt::Display,
{
    // Build JSON-RPC request
    let request = JsonRpcRequest {
        jsonrpc: "2.0".to_string(),
        id: outgoing.id.clone(),
        method: outgoing.method,
        params: Some(outgoing.params),
    };

    let request_json = match serde_json::to_string(&request) {
        Ok(json) => json,
        Err(e) => {
            let _ = outgoing.response_tx.send(Err(Error::Transport(format!(
                "Failed to serialize request: {e}"
            ))));
            return Ok(());
        }
    };

    tracing::debug!(output = %request_json, "Sending request to client");

    // Store pending request. A waiter that already gave up needs no
    // request and no cancellation.
    let id = outgoing.id;
    if !pending_requests.register(id.clone(), outgoing.response_tx, abandon_tx) {
        return Ok(());
    }

    // Send the request
    if let Err(e) = sender.send(Message::Text(request_json.into())).await {
        let message = format!("Failed to send request: {e}");
        pending_requests.fail(std::slice::from_ref(&id), &message);
        return Err(Error::Transport(message));
    }

    Ok(())
}

/// Process a JSON-RPC message
async fn process_message(
    service: &mut JsonRpcService<McpBoxService>,
    router: &McpRouter,
    text: &str,
) -> Result<Option<crate::protocol::JsonRpcResponseMessage>> {
    let parsed: serde_json::Value = match serde_json::from_str(text) {
        Ok(parsed) => parsed,
        Err(error) => {
            return Ok(Some(crate::protocol::JsonRpcResponseMessage::Single(
                crate::transport::stdio::parse_error_response(format!("Invalid JSON: {error}")),
            )));
        }
    };

    // Classify before validating, then response before request: same order
    // as `process_line` (stdio) and `handle_incoming_message` above (#1272,
    // #1335). This transport never sends requests, so a response arriving
    // here is the peer's mistake; ignoring it beats answering with a parse
    // error that names an internal type.
    match crate::framing::classify_frame(&parsed) {
        crate::framing::FrameClass::Notification => {
            let method = parsed.get("method").and_then(|m| m.as_str());
            if let Err(error) = service
                .inspect_incoming_value(&parsed, crate::inspection::McpDirection::ClientToServer)
            {
                tracing::debug!(method, %error, "rejected an invalid notification");
                return Ok(None);
            }
            match serde_json::from_str::<JsonRpcNotification>(text) {
                Ok(notification) => {
                    let mcp_notification = McpNotification::from_jsonrpc(&notification)?;
                    router.handle_notification(mcp_notification);
                }
                Err(_) => tracing::debug!(method, "unparseable notification"),
            }
            return Ok(None);
        }
        crate::framing::FrameClass::Response => {
            tracing::debug!("ignoring an unexpected JSON-RPC response frame");
            return Ok(None);
        }
        crate::framing::FrameClass::Request => {}
    }

    if let Err(error) =
        service.inspect_incoming_value(&parsed, crate::inspection::McpDirection::ClientToServer)
    {
        return Ok(Some(crate::protocol::JsonRpcResponseMessage::Single(
            JsonRpcResponse::error(crate::framing::error_response_id(&parsed, &error), error),
        )));
    }

    // Parse and process as a request. The serde error is not surfaced: for an
    // untagged enum it names the Rust type (#1272).
    let Ok(message) = serde_json::from_str::<JsonRpcMessage>(text) else {
        return Ok(Some(crate::protocol::JsonRpcResponseMessage::Single(
            crate::transport::stdio::parse_error_response("not a valid JSON-RPC request"),
        )));
    };
    let response = service.call_message(message).await?;
    Ok(Some(response))
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
    use serde_json::{Value, json};
    use std::sync::OnceLock;
    use tokio::sync::Notify;
    use tokio::task::JoinHandle;
    use tower::ServiceExt;

    use crate::extract::{Context, RawArgs};
    use crate::{CallToolResult, ToolBuilder};

    struct MemorySocket {
        input: UnboundedSender<Message>,
        output: UnboundedReceiver<Message>,
        server: JoinHandle<()>,
        session: Arc<Session>,
        connected_router: Arc<OnceLock<McpRouter>>,
    }

    impl MemorySocket {
        fn new(router: McpRouter, factory: ServiceFactory) -> Self {
            Self::with_writer(router, factory, |sender| sender)
        }

        fn with_writer<S>(
            router: McpRouter,
            factory: ServiceFactory,
            wrap: impl FnOnce(UnboundedSender<Message>) -> S,
        ) -> Self
        where
            S: Sink<Message> + Unpin + Send + 'static,
            S::Error: std::fmt::Display + Send,
        {
            let (input, receiver) = unbounded();
            let (sender, output) = unbounded();
            let sender = wrap(sender);
            let connected_router = Arc::new(OnceLock::new());
            let capture = connected_router.clone();
            let factory: ServiceFactory = Arc::new(move |router| {
                capture.get_or_init(|| router.clone());
                factory(router)
            });
            let session = Arc::new(Session::new(router, factory));
            let connection_session = session.clone();
            let server = tokio::spawn(async move {
                let cancel_rx = connection_session.cancel_receiver().await;
                let id = connection_session.id.clone();
                handle_socket_bidirectional(
                    (sender, receiver.map(Ok::<_, std::convert::Infallible>)),
                    connection_session,
                    &id,
                    crate::router::Extensions::new(),
                    ProtocolSupport::default(),
                    cancel_rx,
                )
                .await;
            });
            Self {
                input,
                output,
                server,
                session,
                connected_router,
            }
        }

        fn send(&self, frame: Value) {
            self.send_frame(Message::Text(frame.to_string().into()));
        }

        fn send_frame(&self, frame: Message) {
            self.input.unbounded_send(frame).unwrap();
        }

        async fn wait_closed(&mut self) {
            tokio::time::timeout(Duration::from_secs(2), &mut self.server)
                .await
                .expect("server stops")
                .expect("server task completes");
        }

        async fn next(&mut self) -> Message {
            tokio::time::timeout(Duration::from_secs(2), self.output.next())
                .await
                .expect("a frame is written")
                .expect("socket is open")
        }

        async fn response(&mut self) -> Value {
            let Message::Text(text) = self.next().await else {
                panic!("expected a text frame");
            };
            serde_json::from_str(&text).unwrap()
        }

        fn initialize(&self, version: &str) {
            self.send(json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {
                    "protocolVersion": version, "capabilities": {"sampling": {}},
                    "clientInfo": {"name": "test", "version": "0"}
                }
            }));
            self.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        }

        fn call(&self, id: u64, name: &str) {
            self.send(json!({
                "jsonrpc": "2.0", "id": id, "method": "tools/call",
                "params": {"name": name, "arguments": {}}
            }));
        }
    }

    #[derive(Default)]
    struct DispatchGate {
        entered: Notify,
        release: Notify,
    }

    fn gate_requests(gates: impl IntoIterator<Item = (i64, Arc<DispatchGate>)>) -> ServiceFactory {
        let gates: HashMap<_, _> = gates
            .into_iter()
            .map(|(id, gate)| (RequestId::Number(id), gate))
            .collect();
        Arc::new(move |router| {
            let gates = gates.clone();
            McpBoxService::new(tower::service_fn(move |request: RouterRequest| {
                let gate = gates.get(&request.id).cloned();
                let router = router.clone();
                async move {
                    if let Some(gate) = gate {
                        gate.entered.notify_one();
                        gate.release.notified().await;
                    }
                    router.oneshot(request).await
                }
            }))
        })
    }

    async fn wait_for(signal: &Notify) {
        tokio::time::timeout(Duration::from_secs(2), signal.notified())
            .await
            .expect("signal arrives");
    }

    fn create_test_router() -> McpRouter {
        McpRouter::new().server_info("test-server", "1.0.0")
    }

    #[tokio::test]
    async fn direct_sampling_can_receive_its_answer_before_the_tool_returns() {
        use crate::protocol::{CreateMessageParams, SamplingMessage};

        let sample = ToolBuilder::new("sample")
            .description("Await a sample from the client")
            .extractor_handler((), |ctx: Context, RawArgs(_): RawArgs| async move {
                let params = CreateMessageParams::new(vec![SamplingMessage::user("hello")], 10);
                let answer = ctx.sample(params).await?;
                Ok(CallToolResult::text(answer.model))
            })
            .build();
        let mut socket = MemorySocket::new(create_test_router().tool(sample), identity_factory());
        socket.initialize("2025-11-25");
        assert_eq!(socket.response().await["id"], 1);
        socket.call(2, "sample");
        let outgoing = socket.response().await;
        assert_eq!(outgoing["method"], "sampling/createMessage");
        socket.send(json!({
            "jsonrpc": "2.0", "id": outgoing["id"],
            "result": {"role": "assistant", "content": {"type": "text", "text": "hi"}, "model": "test-model"}
        }));

        let response = socket.response().await;
        assert_eq!(response["id"], 2);
        assert_eq!(response["result"]["content"][0]["text"], "test-model");
        socket.input.unbounded_send(Message::Close(None)).unwrap();
        assert!(socket.output.next().await.is_none());
    }

    #[test]
    fn initialize_queue_checks_frame_and_byte_limits_independently() {
        assert!(initialize_queue_has_capacity(
            MAX_INITIALIZE_QUEUE_FRAMES - 1,
            MAX_INITIALIZE_QUEUE_BYTES - 1,
            1
        ));
        assert!(!initialize_queue_has_capacity(
            MAX_INITIALIZE_QUEUE_FRAMES,
            0,
            1
        ));
        assert!(!initialize_queue_has_capacity(
            1,
            MAX_INITIALIZE_QUEUE_BYTES,
            1
        ));
    }

    #[test]
    fn immediate_envelopes_follow_the_receive_path_classification() {
        assert!(can_handle_immediately(r#"{"id":null,"result":null}"#));
        assert!(can_handle_immediately(
            r#"{"id":1,"error":{"code":-32602}}"#
        ));
        assert!(can_handle_immediately(
            r#"{"id":null,"id":1,"result":null,"result":{}}"#
        ));
        assert!(can_handle_immediately(
            r#"{"method":"notifications\/cancelled","params":{}}"#
        ));
        assert!(!can_handle_immediately(
            r#"{"method":null,"id":1,"result":null}"#
        ));
        assert!(!can_handle_immediately(r#"{"method":"ping","id":1}"#));
        assert!(!can_handle_immediately(r#"[{"id":1,"result":null}]"#));
    }

    #[tokio::test]
    async fn initialize_fences_pipelined_requests_without_blocking_socket_control() {
        let initialize = Arc::new(DispatchGate::default());
        let earlier = Arc::new(DispatchGate::default());
        let slower = Arc::new(DispatchGate::default());
        let factory = gate_requests([
            (1, initialize.clone()),
            (2, earlier.clone()),
            (3, slower.clone()),
        ]);
        let router = create_test_router();
        let session = router.session().clone();
        let mut socket = MemorySocket::new(router, factory);
        socket.send(json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}));
        socket.send(json!({"jsonrpc": "2.0", "id": 3, "method": "ping"}));
        wait_for(&earlier.entered).await;
        wait_for(&slower.entered).await;
        socket.initialize("2025-03-26");
        wait_for(&initialize.entered).await;
        socket.send(json!([{"jsonrpc": "2.0", "id": 4, "method": "ping"}]));

        earlier.release.notify_one();
        assert_eq!(socket.response().await["id"], 2);
        socket.send_frame(Message::Ping(vec![1].into()));
        assert_eq!(socket.next().await, Message::Pong(vec![1].into()));
        initialize.release.notify_one();

        let initialized = socket.response().await;
        assert_eq!(initialized["id"], 1);
        assert_eq!(initialized["result"]["protocolVersion"], "2025-03-26");
        let batch = socket.response().await;
        assert_eq!(batch[0]["id"], 4);
        assert_eq!(batch[0]["result"], json!({}));
        assert!(session.is_initialized());
        slower.release.notify_one();
        assert_eq!(socket.response().await["id"], 3);
    }

    #[tokio::test]
    async fn cancel_before_dispatch_omits_only_the_named_batch_member() {
        let router = create_test_router().with_own_in_flight();
        let connection = CancellationToken::new();
        let support = ProtocolSupport::try_new(["2025-03-26"]).unwrap();
        let service =
            JsonRpcService::new((identity_factory())(router.clone())).protocol_support(support);
        let pending = PendingClientRequests::new();
        let receive =
            |text| handle_incoming_message(text, &service, &router, &pending, &connection, true);
        let Some(Incoming::Request(request)) = receive(
            r#"[{"jsonrpc":"2.0","id":2,"method":"ping"},{"jsonrpc":"2.0","id":3,"method":"ping"}]"#,
        )
        .unwrap() else {
            panic!("expected a request");
        };
        assert!(
            receive(
                r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":2}}"#,
            )
            .unwrap()
            .is_none()
        );

        let mut in_flight = JoinSet::new();
        assert!(matches!(
            request.dispatch(&service, &mut in_flight),
            Dispatch::Spawned { .. }
        ));
        let response = in_flight
            .join_next()
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .unwrap();
        let response = serde_json::to_value(response).unwrap();
        assert_eq!(response, json!([{"jsonrpc": "2.0", "id": 3, "result": {}}]));
    }

    #[tokio::test]
    async fn panicking_tool_gets_a_correlated_internal_error() {
        async fn panic_in_handler(_: RawArgs) -> Result<CallToolResult> {
            panic!("private handler panic");
        }

        let panics = ToolBuilder::new("panics")
            .description("Panic inside a tracked dispatch")
            .extractor_handler((), panic_in_handler)
            .build();
        let mut socket = MemorySocket::new(create_test_router().tool(panics), identity_factory());
        socket.initialize("2025-11-25");
        assert_eq!(socket.response().await["id"], 1);
        socket.call(2, "panics");
        let reply = socket.response().await;
        assert_eq!(reply["id"], 2);
        assert_eq!(reply["error"]["code"], -32603);
        assert_eq!(reply["error"]["message"], "Request dispatch task panicked");

        socket.send(json!({"jsonrpc": "2.0", "id": 3, "method": "ping"}));
        assert_eq!(
            socket.response().await,
            json!({"jsonrpc": "2.0", "id": 3, "result": {}})
        );
    }

    #[tokio::test(start_paused = true)]
    async fn back_to_back_cancel_frames_leave_the_queued_request_unanswered() {
        let initialize = Arc::new(DispatchGate::default());
        let factory = gate_requests([(1, initialize.clone())]);
        let mut socket = MemorySocket::new(create_test_router(), factory);
        socket.initialize("2025-11-25");
        wait_for(&initialize.entered).await;
        socket.send(json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}));
        socket.send(json!({
            "jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 2}
        }));
        socket.send_frame(Message::Ping(vec![1].into()));
        assert_eq!(socket.next().await, Message::Pong(vec![1].into()));

        initialize.release.notify_one();
        assert_eq!(socket.response().await["id"], 1);
        socket.send(json!({"jsonrpc": "2.0", "id": 3, "method": "ping"}));
        assert_eq!(socket.response().await["id"], 3);
        // Paused time advances once runnable tasks have had a chance to write.
        assert!(
            tokio::time::timeout(Duration::from_millis(1), socket.output.next())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn replacing_the_connection_sends_close_and_cancels_the_handler() {
        let entered = Arc::new(Notify::new());
        let cancelled = Arc::new(Notify::new());
        let wait = ToolBuilder::new("wait")
            .description("Wait for connection cancellation")
            .extractor_handler((), {
                let (entered, cancelled) = (entered.clone(), cancelled.clone());
                move |ctx: Context| {
                    let (entered, cancelled) = (entered.clone(), cancelled.clone());
                    async move {
                        entered.notify_one();
                        ctx.cancelled().await;
                        cancelled.notify_one();
                        Ok(CallToolResult::text("cancelled"))
                    }
                }
            })
            .build();
        let mut socket = MemorySocket::new(create_test_router().tool(wait), identity_factory());
        socket.initialize("2025-11-25");
        assert_eq!(socket.response().await["id"], 1);
        socket.call(2, "wait");
        wait_for(&entered).await;

        let replacement = socket.session.replace_connection().await;
        let Message::Close(Some(close)) = socket.next().await else {
            panic!("expected a close frame");
        };
        assert_eq!(close.code, 1000);
        assert!(!*replacement.borrow());
        wait_for(&cancelled).await;
        socket.wait_closed().await;
        assert!(socket.output.next().await.is_none());
    }

    #[tokio::test]
    async fn disconnect_releases_a_full_outgoing_queue() {
        let writer_entered = Arc::new(Notify::new());
        let disconnect = Arc::new(Notify::new());
        let fill = Arc::new(Notify::new());
        let full = Arc::new(Notify::new());
        let (result_tx, mut results) = tokio::sync::mpsc::unbounded_channel();
        let flood = ToolBuilder::new("flood")
            .description("Fill the outgoing request queue")
            .extractor_handler((), {
                let fill = fill.clone();
                let full = full.clone();
                move |ctx: Context, RawArgs(_): RawArgs| {
                    let (fill, full, result_tx) = (fill.clone(), full.clone(), result_tx.clone());
                    async move {
                        fill.notified().await;
                        let mut requests: Vec<_> = (0..=OUTGOING_REQUEST_CAPACITY)
                            .map(|_| Box::pin(ctx.request_raw("ping", json!({}))))
                            .collect();
                        for request in &mut requests {
                            assert!(futures::poll!(request.as_mut()).is_pending());
                        }
                        full.notify_one();
                        result_tx
                            .send(futures::future::join_all(requests).await)
                            .unwrap();
                        Ok(CallToolResult::text("released"))
                    }
                }
            })
            .build();
        let mut socket = MemorySocket::with_writer(
            create_test_router().tool(flood),
            identity_factory(),
            |sender| {
                Box::pin(sender.sink_map_err(|_| "receiver closed").with({
                    let writer_entered = writer_entered.clone();
                    let disconnect = disconnect.clone();
                    move |frame| {
                        let (writer_entered, disconnect) =
                            (writer_entered.clone(), disconnect.clone());
                        async move {
                            if matches!(frame, Message::Pong(_)) {
                                writer_entered.notify_one();
                                disconnect.notified().await;
                                return Err("connection reset");
                            }
                            Ok(frame)
                        }
                    }
                }))
            },
        );
        socket.initialize("2025-11-25");
        assert_eq!(socket.response().await["id"], 1);
        socket.call(2, "flood");
        // Block a write so the socket loop cannot take any outgoing requests.
        socket.send_frame(Message::Ping(vec![1].into()));
        wait_for(&writer_entered).await;
        fill.notify_one();
        wait_for(&full).await;
        disconnect.notify_one();

        let results = tokio::time::timeout(Duration::from_secs(2), results.recv())
            .await
            .unwrap()
            .unwrap();
        for result in &results[..OUTGOING_REQUEST_CAPACITY] {
            assert!(
                matches!(result, Err(Error::Internal(message)) if message == "Failed to receive response: channel closed")
            );
        }
        assert!(
            matches!(&results[OUTGOING_REQUEST_CAPACITY], Err(Error::Internal(message)) if message == "Failed to send request: channel closed")
        );
        socket.wait_closed().await;
        assert!(socket.output.next().await.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn closing_the_socket_untracks_active_and_queued_request_ids() {
        let initialize = Arc::new(DispatchGate::default());
        let earlier = Arc::new(DispatchGate::default());
        let factory = gate_requests([(1, initialize.clone()), (2, earlier.clone())]);
        let mut socket = MemorySocket::new(create_test_router(), factory);
        socket.send(json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}));
        wait_for(&earlier.entered).await;
        socket.initialize("2025-11-25");
        wait_for(&initialize.entered).await;
        socket.send(json!({"jsonrpc": "2.0", "id": 3, "method": "ping"}));
        socket.send_frame(Message::Ping(vec![1].into()));
        assert_eq!(socket.next().await, Message::Pong(vec![1].into()));

        let router = socket.connected_router.get().unwrap().clone();
        assert_eq!(router.in_flight_request_count(), 2);
        socket.send_frame(Message::Close(None));
        socket.wait_closed().await;
        assert_eq!(router.in_flight_request_count(), 0);
        assert!(socket.output.next().await.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn close_releases_pending_waiters_and_aborts_after_cancellation_grace() {
        struct SignalOnDrop(Arc<Notify>);

        impl Drop for SignalOnDrop {
            fn drop(&mut self) {
                self.0.notify_one();
            }
        }

        let started = Arc::new(Notify::new());
        let dropped = Arc::new(Notify::new());
        let stuck = ToolBuilder::new("stuck")
            .description("Ignore cancellation until the task is dropped")
            .extractor_handler((), {
                let started = started.clone();
                let dropped = dropped.clone();
                move |RawArgs(_): RawArgs| {
                    let started = started.clone();
                    let dropped = dropped.clone();
                    async move {
                        let _on_drop = SignalOnDrop(dropped);
                        started.notify_one();
                        std::future::pending::<crate::error::Result<CallToolResult>>().await
                    }
                }
            })
            .build();
        let (observed, mut cancelled) = tokio::sync::mpsc::unbounded_channel();
        let wait = ToolBuilder::new("wait")
            .description("Wait for the peer or connection failure")
            .extractor_handler((), move |ctx: Context, RawArgs(_): RawArgs| {
                let observed = observed.clone();
                async move {
                    let result = ctx.request_raw("ping", json!({})).await;
                    observed
                        .send((ctx.is_cancelled(), result.is_err()))
                        .unwrap();
                    Ok(CallToolResult::text("released"))
                }
            })
            .build();
        let router = create_test_router().tool(stuck).tool(wait);
        let mut socket = MemorySocket::new(router, identity_factory());
        socket.initialize("2025-11-25");
        assert_eq!(socket.response().await["id"], 1);
        socket.call(2, "stuck");
        tokio::time::timeout(Duration::from_secs(2), started.notified())
            .await
            .unwrap();
        socket.call(3, "wait");
        assert_eq!(socket.response().await["method"], "ping");
        socket.input.unbounded_send(Message::Close(None)).unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), cancelled.recv())
                .await
                .unwrap(),
            Some((true, true))
        );
        assert!(!socket.server.is_finished());
        tokio::time::advance(CANCEL_GRACE).await;
        socket.wait_closed().await;
        tokio::time::timeout(Duration::from_secs(2), dropped.notified())
            .await
            .unwrap();
        assert!(socket.output.next().await.is_none());
    }

    /// A sink whose every write fails, like a socket that has gone away.
    struct BrokenSink;

    impl futures::Sink<Message> for BrokenSink {
        type Error = String;

        fn poll_ready(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::result::Result<(), String>> {
            std::task::Poll::Ready(Ok(()))
        }

        fn start_send(
            self: std::pin::Pin<&mut Self>,
            _item: Message,
        ) -> std::result::Result<(), String> {
            Err("connection reset".to_string())
        }

        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::result::Result<(), String>> {
            std::task::Poll::Ready(Ok(()))
        }

        fn poll_close(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::result::Result<(), String>> {
            std::task::Poll::Ready(Ok(()))
        }
    }

    /// A request that cannot be written is failed for its waiter and left
    /// unregistered, so it can never be cancelled later; the caller is told
    /// to stop writing.
    #[tokio::test]
    async fn failed_request_write_fails_the_waiter_and_stops_the_writer() {
        let pending = PendingClientRequests::new();
        let (abandon_tx, mut abandon_rx) = abandon_channel();
        let (response_tx, response_rx) = tokio::sync::oneshot::channel();
        let outgoing = OutgoingRequest {
            id: RequestId::Number(1),
            method: "sampling/createMessage".to_string(),
            params: serde_json::json!({}),
            response_tx,
        };

        let result = send_outgoing_request(outgoing, &pending, abandon_tx, &mut BrokenSink).await;

        assert!(matches!(result, Err(Error::Transport(_))), "{result:?}");
        let delivered = response_rx.await.expect("the waiter is answered");
        assert!(
            matches!(&delivered, Err(Error::Transport(m)) if m.contains("connection reset")),
            "{delivered:?}"
        );
        // The watcher ended without reporting an abandonment.
        let next = tokio::time::timeout(std::time::Duration::from_secs(2), abandon_rx.recv())
            .await
            .expect("the abandon channel closes");
        assert_eq!(next, None);
        assert_eq!(
            pending.complete(&RequestId::Number(1), Ok(serde_json::json!({}))),
            crate::transport::pending::Completion::Unknown
        );
    }

    /// The client's reply to a server-to-client request, arriving on the
    /// bidirectional receive path, completes the registry entry: the waiter
    /// gets the result and nothing is reported as abandoned.
    #[tokio::test]
    async fn client_reply_on_the_receive_path_completes_the_request() {
        let router = create_test_router();
        let service = JsonRpcService::new((identity_factory())(router.clone()));
        let pending = PendingClientRequests::new();
        let (abandon_tx, mut abandon_rx) = abandon_channel();
        let (response_tx, response_rx) = tokio::sync::oneshot::channel();
        assert!(pending.register(RequestId::Number(1), response_tx, abandon_tx));

        // Byte for byte what the wire test sends.
        let reply = serde_json::json!({
            "jsonrpc": "2.0", "id": 1,
            "result": {"role": "assistant", "content": {"type": "text", "text": "hi"}, "model": "m"}
        })
        .to_string();
        let input = handle_incoming_message(
            &reply,
            &service,
            &router,
            &pending,
            &CancellationToken::new(),
            false,
        )
        .expect("a reply needs no write");
        assert!(input.is_none());

        let delivered = response_rx.await.unwrap().expect("delivered as a result");
        assert_eq!(delivered["model"], "m");
        let next = tokio::time::timeout(std::time::Duration::from_secs(2), abandon_rx.recv())
            .await
            .expect("the abandon channel closes");
        assert_eq!(next, None);
    }

    #[tokio::test]
    async fn test_websocket_transport_builds() {
        let transport = WebSocketTransport::new(create_test_router());
        let _router = transport.into_router();
    }

    #[tokio::test]
    async fn test_websocket_transport_at_path() {
        let transport = WebSocketTransport::new(create_test_router());
        let _router = transport.into_router_at("/mcp");
    }

    #[cfg(feature = "oauth")]
    #[tokio::test]
    async fn test_oauth_metadata_route_is_path_aware() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;

        let metadata =
            crate::oauth::ProtectedResourceMetadata::new("https://mcp.example.com/tenant/ws")
                .authorization_server("https://auth.example.com");
        let app = WebSocketTransport::new(create_test_router())
            .oauth(metadata)
            .into_router_at("/tenant/ws");
        let request = Request::builder()
            .uri("/.well-known/oauth-protected-resource/tenant/ws")
            .body(Body::empty())
            .unwrap();
        let response = app.oneshot(request).await.unwrap();

        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_layer_with_identity() {
        // Verify that .layer() compiles and produces a working transport
        let transport = WebSocketTransport::new(create_test_router())
            .layer(tower::layer::util::Identity::new());
        let _router = transport.into_router();
    }

    #[tokio::test]
    async fn test_layer_with_timeout() {
        use std::time::Duration;
        use tower::timeout::TimeoutLayer;

        let transport = WebSocketTransport::new(create_test_router())
            .layer(TimeoutLayer::new(Duration::from_secs(30)));
        let _router = transport.into_router();
    }

    #[tokio::test]
    async fn test_layer_with_composed_layers() {
        use std::time::Duration;
        use tower::ServiceBuilder;
        use tower::timeout::TimeoutLayer;

        let transport = WebSocketTransport::new(create_test_router()).layer(
            ServiceBuilder::new()
                .layer(TimeoutLayer::new(Duration::from_secs(30)))
                .concurrency_limit(100)
                .into_inner(),
        );
        let _router = transport.into_router();
    }

    #[test]
    fn test_parse_mcp_subprotocols_empty() {
        let headers = axum::http::HeaderMap::new();
        let result = parse_mcp_subprotocols(&headers, &ProtocolSupport::default());
        assert!(result.auth_token.is_none());
        assert!(result.protocol_version.is_none());
        assert!(result.selected.is_empty());
    }

    #[test]
    fn test_parse_mcp_subprotocols_auth_and_version() {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            "sec-websocket-protocol",
            "mcp.auth.my-secret-token, mcp.version.2025-11-25"
                .parse()
                .unwrap(),
        );
        let result = parse_mcp_subprotocols(&headers, &ProtocolSupport::default());
        assert_eq!(result.auth_token.as_deref(), Some("my-secret-token"));
        assert_eq!(result.protocol_version.as_deref(), Some("2025-11-25"));
        assert_eq!(result.selected.len(), 2);
    }

    #[test]
    fn test_parse_mcp_subprotocols_unsupported_version() {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            "sec-websocket-protocol",
            "mcp.version.1999-01-01".parse().unwrap(),
        );
        let result = parse_mcp_subprotocols(&headers, &ProtocolSupport::default());
        assert!(result.protocol_version.is_none());
        assert!(result.selected.is_empty());
    }

    #[test]
    fn test_parse_mcp_subprotocols_older_supported_version() {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            "sec-websocket-protocol",
            "mcp.version.2025-03-26".parse().unwrap(),
        );
        let result = parse_mcp_subprotocols(&headers, &ProtocolSupport::default());
        assert_eq!(result.protocol_version.as_deref(), Some("2025-03-26"));
        assert_eq!(result.selected.len(), 1);
    }

    #[test]
    fn test_parse_mcp_subprotocols_auth_only() {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            "sec-websocket-protocol",
            "mcp.auth.bearer-xyz123".parse().unwrap(),
        );
        let result = parse_mcp_subprotocols(&headers, &ProtocolSupport::default());
        assert_eq!(result.auth_token.as_deref(), Some("bearer-xyz123"));
        assert!(result.protocol_version.is_none());
    }

    #[test]
    fn test_parse_mcp_subprotocols_ignores_unknown() {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            "sec-websocket-protocol",
            "graphql-ws, mcp.auth.token, mcp.version.2025-11-25, other-protocol"
                .parse()
                .unwrap(),
        );
        let result = parse_mcp_subprotocols(&headers, &ProtocolSupport::default());
        assert_eq!(result.auth_token.as_deref(), Some("token"));
        assert_eq!(result.protocol_version.as_deref(), Some("2025-11-25"));
        // Only MCP subprotocols are selected
        assert_eq!(result.selected.len(), 2);
    }

    #[cfg(feature = "stateless")]
    #[test]
    fn websocket_subprotocol_uses_exact_runtime_allow_list() {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            "sec-websocket-protocol",
            "mcp.version.2026-07-28, mcp.version.2025-11-25"
                .parse()
                .unwrap(),
        );

        let stable = parse_mcp_subprotocols(&headers, &ProtocolSupport::stable());
        assert_eq!(stable.protocol_version.as_deref(), Some("2025-11-25"));
        assert_eq!(stable.selected, vec!["mcp.version.2025-11-25"]);

        let final_only = ProtocolSupport::try_new(["2026-07-28"]).unwrap();
        let final_selected = parse_mcp_subprotocols(&headers, &final_only);
        assert_eq!(
            final_selected.protocol_version.as_deref(),
            Some("2026-07-28")
        );
        assert_eq!(final_selected.selected, vec!["mcp.version.2026-07-28"]);
    }

    #[cfg(feature = "stateless")]
    #[tokio::test]
    async fn websocket_request_body_selects_final_lifecycle() {
        let router = create_test_router();
        let service = identity_factory()(router.clone());
        let mut service = JsonRpcService::new(service)
            .protocol_support(ProtocolSupport::try_new(["2026-07-28"]).unwrap());
        let request = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "server/discover",
            "params": {
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientCapabilities": {}
                }
            }
        });

        let response = process_message(&mut service, &router, &request.to_string())
            .await
            .unwrap()
            .expect("request response");
        let response = serde_json::to_value(response).unwrap();
        assert_eq!(response["result"]["resultType"], "complete");
        assert_eq!(response["result"]["ttlMs"], 0);
        assert_eq!(response["result"]["cacheScope"], "private");
        assert_eq!(response["result"]["supportedVersions"][0], "2026-07-28");
    }

    async fn websocket_batch_response(revision: &str) -> serde_json::Value {
        let router = create_test_router();
        let service = identity_factory()(router.clone());
        let mut service = JsonRpcService::new(service);
        let initialize = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 0,
            "method": "initialize",
            "params": {
                "protocolVersion": revision,
                "capabilities": {},
                "clientInfo": {"name": "test", "version": "1.0"}
            }
        });
        process_message(&mut service, &router, &initialize.to_string())
            .await
            .unwrap();
        router.handle_notification(McpNotification::Initialized);

        let batch = serde_json::json!([
            {"jsonrpc": "2.0", "id": 1, "method": "ping"},
            {"jsonrpc": "2.0", "id": 2, "method": "tools/list"}
        ]);
        let response = process_message(&mut service, &router, &batch.to_string())
            .await
            .unwrap()
            .expect("batch response");
        serde_json::to_value(response).unwrap()
    }

    #[tokio::test]
    async fn websocket_accepts_batch_for_2025_03() {
        let response = websocket_batch_response("2025-03-26").await;
        assert_eq!(response.as_array().map(Vec::len), Some(2));
    }

    #[tokio::test]
    async fn websocket_rejects_batch_for_2025_11() {
        let response = websocket_batch_response("2025-11-25").await;
        assert_eq!(response["error"]["code"], -32600);
        assert!(
            response["error"]["message"]
                .as_str()
                .unwrap()
                .contains("does not permit top-level JSON-RPC batches")
        );
    }

    #[tokio::test]
    async fn websocket_rejects_batch_for_2025_06() {
        let response = websocket_batch_response("2025-06-18").await;
        assert_eq!(response["error"]["code"], -32600);
        assert!(
            response["error"]["message"]
                .as_str()
                .unwrap()
                .contains("does not permit top-level JSON-RPC batches")
        );
    }

    // ========================================================================
    // #1335: the id `handle_incoming_message` answers with if `call_message`
    // fails after `message` already parsed.
    //
    // `call_message` only returns `Err` for conditions outside the ordinary
    // request/response surface (`Error::Serialization`, the router's inner
    // service is `Infallible`), so a live socket cannot currently drive that
    // branch. `correlating_id` is tested directly instead of end to end.
    // ========================================================================

    #[test]
    fn correlating_id_uses_the_single_requests_own_id() {
        let request = JsonRpcRequest::new(7, "ping");
        let message = JsonRpcMessage::Single(request);
        assert_eq!(correlating_id(&message), Some(RequestId::Number(7)));
    }

    #[test]
    fn correlating_id_has_nothing_to_correlate_for_a_batch() {
        let message = JsonRpcMessage::Batch(vec![
            JsonRpcRequest::new(1, "ping"),
            JsonRpcRequest::new(2, "ping"),
        ]);
        assert_eq!(correlating_id(&message), None);
    }

    #[tokio::test]
    async fn test_session_cancel_receiver() {
        let router = create_test_router();
        let session = Session::new(router, identity_factory());
        let mut rx = session.cancel_receiver().await;

        // Should not be cancelled initially
        assert!(!*rx.borrow());

        // After replace_connection, old receiver should see cancellation
        let _new_rx = session.replace_connection().await;
        rx.changed().await.unwrap();
        assert!(*rx.borrow());
    }

    #[tokio::test]
    async fn test_session_replace_connection_new_rx_starts_clean() {
        let router = create_test_router();
        let session = Session::new(router, identity_factory());

        // First connection
        let _rx1 = session.cancel_receiver().await;

        // Replace: old connection cancelled, new starts clean
        let rx2 = session.replace_connection().await;
        assert!(!*rx2.borrow(), "New receiver should start as not-cancelled");
    }

    #[tokio::test]
    async fn test_session_store_reconnect() {
        let router = create_test_router();
        let store = SessionStore::new();

        let (session, mut rx1) = store
            .create(router.with_fresh_session(), identity_factory())
            .await;
        let session_id = session.id.clone();

        // Reconnect should cancel the first connection
        let result = store.reconnect(&session_id).await;
        assert!(result.is_some());
        let (_session2, rx2) = result.unwrap();

        // Old receiver should see cancellation
        rx1.changed().await.unwrap();
        assert!(*rx1.borrow());

        // New receiver should be clean
        assert!(!*rx2.borrow());
    }
}
