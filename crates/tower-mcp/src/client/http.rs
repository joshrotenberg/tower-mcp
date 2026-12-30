//! HTTP client transport for remote MCP servers.
//!
//! Provides [`HttpClientTransport`] which connects to an MCP server using
//! the Streamable HTTP transport protocol (MCP spec 2025-11-25). Manages
//! session lifecycle, SSE stream for server notifications, and HTTP POST
//! for client requests.
//!
//! # Example
//!
//! ```rust,no_run
//! use tower_mcp::client::{McpClient, HttpClientTransport};
//!
//! # async fn example() -> Result<(), tower_mcp::BoxError> {
//! let transport = HttpClientTransport::new("http://localhost:3000");
//! let client = McpClient::connect(transport).await?;
//!
//! let info = client.initialize("my-client", "1.0.0").await?;
//! println!("Connected to: {}", info.server_info.name);
//! # Ok(())
//! # }
//! ```
//!
//! # Authentication
//!
//! Transport diagnostics omit request/redirect URLs, raw HTTP error bodies,
//! and arbitrary source chains, which can contain credentials. MCP JSON-RPC
//! errors are still forwarded as protocol data; [`HttpStatusDetails`] retains
//! authentication challenges and retry metadata. Treat that data as sensitive
//! when logging it yourself.
//!
//! ```rust,no_run
//! use tower_mcp::client::{McpClient, HttpClientTransport};
//!
//! # async fn example() -> Result<(), tower_mcp::BoxError> {
//! // Bearer token
//! let transport = HttpClientTransport::new("http://localhost:3000")
//!     .bearer_token("sk-your-token-here");
//!
//! // Custom API key header
//! let transport = HttpClientTransport::new("http://localhost:3000")
//!     .api_key_header("X-API-Key", "your-key");
//!
//! // Basic auth
//! let transport = HttpClientTransport::new("http://localhost:3000")
//!     .basic_auth("user", "password");
//! # Ok(())
//! # }
//! ```

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use tokio::sync::{Notify, RwLock, mpsc, watch};
use tokio::task::JoinHandle;

use super::transport::{ClientTransport, RequestFailure, TransportEvent};
use crate::error::{Delivery, Error, JsonRpcError, Result};
use crate::header_annotations::{CustomHeaderMapping, custom_header_mappings};
use crate::protocol::{RequestId, notifications};

const MCP_METHOD_HEADER: &str = "mcp-method";
const MCP_NAME_HEADER: &str = "mcp-name";
const MCP_PARAM_HEADER_PREFIX: &str = "mcp-param-";
const BASE64_SENTINEL_PREFIX: &str = "=?base64?";
const BASE64_SENTINEL_SUFFIX: &str = "?=";
/// Timeout for the best-effort session-termination `DELETE`, used by both
/// `close()` and the `Drop` impl.
const SESSION_DELETE_TIMEOUT: Duration = Duration::from_secs(5);

#[cfg(feature = "oauth-client")]
#[derive(Clone)]
struct ScopeEscalationRuntime {
    handler: Arc<dyn OAuthScopeEscalationHandler>,
    state: Arc<tokio::sync::Mutex<ScopeEscalationState>>,
    max_attempts: usize,
}

#[cfg(feature = "oauth-client")]
struct ScopeEscalationState {
    scopes: Vec<String>,
    revision: usize,
}

#[cfg(feature = "oauth-client")]
impl ScopeEscalationRuntime {
    fn new<P>(handler: Arc<P>, config: OAuthScopeEscalationConfig) -> Self
    where
        P: OAuthScopeEscalationHandler,
    {
        Self {
            handler,
            state: Arc::new(tokio::sync::Mutex::new(ScopeEscalationState {
                scopes: config.initial_scopes().to_vec(),
                revision: 0,
            })),
            max_attempts: config.maximum_attempts(),
        }
    }

    async fn respond_to_challenge(
        &self,
        challenge: OAuthScopeChallenge,
        resource: &str,
        operation: &str,
        attempt: usize,
        observed_revision: usize,
    ) -> std::result::Result<ScopeEscalationDecision, OAuthClientError> {
        // Serialize the complete reauthorization flow. A second operation
        // challenged by the same scope can reuse the token produced by the
        // first rather than opening a duplicate browser/headless flow.
        let mut state = self.state.lock().await;
        let previous_scopes = state.scopes.clone();
        let mut requested_scopes = previous_scopes.clone();
        for scope in &challenge.required_scopes {
            if !requested_scopes.contains(scope) {
                requested_scopes.push(scope.clone());
            }
        }

        if requested_scopes == previous_scopes && state.revision > observed_revision {
            return Ok(ScopeEscalationDecision {
                revision: state.revision,
            });
        }
        // The scope may have been requested previously without being granted,
        // or the token may otherwise be stale. Reauthorize the same union
        // again, but only within the caller's hard attempt limit.

        self.handler
            .reauthorize(OAuthScopeEscalationRequest {
                resource: resource.to_string(),
                operation: operation.to_string(),
                challenge,
                previous_scopes,
                requested_scopes: requested_scopes.clone(),
                attempt,
            })
            .await?;

        state.scopes = requested_scopes;
        state.revision += 1;
        Ok(ScopeEscalationDecision {
            revision: state.revision,
        })
    }
}

#[cfg(feature = "oauth-client")]
struct ScopeEscalationDecision {
    revision: usize,
}

#[cfg(feature = "oauth-client")]
use super::oauth::{
    OAuthBearerChallenge, OAuthClientError, OAuthScopeChallenge, OAuthScopeEscalationConfig,
    OAuthScopeEscalationHandler, OAuthScopeEscalationRequest, TokenProvider,
};

/// Configuration for [`HttpClientTransport`].
///
/// # Example
///
/// ```rust,no_run
/// use tower_mcp::client::{HttpClientTransport, HttpClientConfig};
/// use std::time::Duration;
///
/// let config = HttpClientConfig {
///     request_timeout: Duration::from_secs(60),
///     ..Default::default()
/// };
/// let transport = HttpClientTransport::with_config("http://localhost:3000", config);
/// ```
#[derive(Debug, Clone)]
pub struct HttpClientConfig {
    /// Custom headers to include on every request (e.g., auth tokens).
    pub headers: HashMap<String, String>,
    /// Whether to automatically open the standalone SSE notification stream
    /// after initialization. Associated POST response streams used for
    /// sampling, elicitation, and roots requests work independently.
    /// Default: `true`.
    pub auto_sse: bool,
    /// Capacity of the internal message channel.
    /// Default: 256.
    pub channel_capacity: usize,
    /// Timeout for HTTP requests.
    /// Default: 30 seconds.
    pub request_timeout: Duration,
    /// Timeout for notification POSTs (frames without an `id`), capped at
    /// `request_timeout`.
    ///
    /// Notifications are awaited inline so `notifications/initialized` is
    /// ordered ahead of the first request, which blocks the client's message
    /// loop for the duration. This bounds that block independently of
    /// `request_timeout` so a server that stalls a notification's `202` cannot
    /// freeze the client for the full request timeout.
    /// Default: 5 seconds.
    pub notification_timeout: Duration,
    /// Whether to attempt SSE reconnection on disconnect.
    /// Default: `true`.
    pub sse_reconnect: bool,
    /// Delay before SSE reconnection attempts.
    /// Default: 1 second.
    pub sse_reconnect_delay: Duration,
    /// Maximum SSE reconnection attempts before giving up.
    /// Default: 5.
    pub max_sse_reconnect_attempts: u32,
    /// Whether to support automatic session recovery on expiry.
    /// When enabled, HTTP 404 responses (with a session ID attached) and
    /// JSON-RPC -32005 errors trigger re-initialization. A 404 counts
    /// whatever its body holds. A 404 on the legacy notification listener
    /// restores the session and listener. An outstanding request whose
    /// execution is uncertain fails without replay.
    /// Default: `true`.
    pub session_recovery: bool,
    /// Maximum size in bytes buffered for a single SSE event.
    ///
    /// A server that streams an event without ever terminating it would
    /// otherwise grow the parse buffer without bound. When a single
    /// event's buffered size exceeds this cap, the stream is terminated
    /// with [`Error::SseEventTooLarge`]. On a POST's response stream only
    /// that request fails, with the error as its message; the transport
    /// stays connected.
    /// Default: 16 MiB (matching rmcp).
    pub max_sse_event_size: usize,
    /// Maximum size in bytes buffered for a single non-SSE response body: a
    /// JSON-RPC response on the request path, or an error body.
    ///
    /// A server that answers with a JSON body that never ends (or is simply
    /// very large) would otherwise be buffered into memory without bound
    /// until the request timeout fires. This is checked against
    /// `Content-Length` up front and while streaming, so a response over the
    /// cap fails that request with a transport error instead; the
    /// connection itself is left open. Error bodies (used only in messages)
    /// are truncated rather than failed, independent of this setting.
    /// Default: 16 MiB (matching `max_sse_event_size`).
    pub max_response_body_size: usize,
    /// Whether to follow a redirect to a different origin (scheme, host, or
    /// port) than the one the request was sent to.
    ///
    /// By default the client follows only same-origin redirects, so a
    /// same-host `307`/`308` still works, but a server (or an attacker who
    /// controls a `Location` response) cannot redirect a request to another
    /// host and have this client forward it there. This matters because
    /// every header on the request, including custom headers set via
    /// [`HttpClientConfig::headers`] (`bearer_token`, `api_key_header`,
    /// `header`) and `mcp-session-id`, is resent to the redirect target;
    /// reqwest's own stripping only covers `Authorization`, `Cookie`, and
    /// `Proxy-Authorization`. Set this to `true` only when the server is
    /// known to redirect across origins and the forwarded headers are safe
    /// to disclose there. A redirect from `https` to a non-`https` scheme is
    /// never followed, even with this enabled, since that would send those
    /// headers in plaintext.
    ///
    /// This only widens where a redirect may lead. Whatever the origin, the
    /// client follows only `307` and `308`: they resend the request with its
    /// method and body, whereas `301`, `302`, and `303` would turn the
    /// JSON-RPC `POST` into a bodyless `GET`. Those statuses are not followed;
    /// the request fails with the 3xx status, so point the client at the
    /// final URL.
    /// Default: `false`.
    pub follow_cross_origin_redirects: bool,
}

/// Default maximum buffered size for a single SSE event (16 MiB, matching
/// rmcp). See [`HttpClientConfig::max_sse_event_size`].
pub const DEFAULT_MAX_SSE_EVENT_SIZE: usize = 16 * 1024 * 1024;

/// Default maximum buffered size for a single non-SSE response body.
/// Matches [`DEFAULT_MAX_SSE_EVENT_SIZE`]. See
/// [`HttpClientConfig::max_response_body_size`].
pub const DEFAULT_MAX_RESPONSE_BODY_SIZE: usize = DEFAULT_MAX_SSE_EVENT_SIZE;

impl Default for HttpClientConfig {
    fn default() -> Self {
        Self {
            headers: HashMap::new(),
            auto_sse: true,
            channel_capacity: 256,
            request_timeout: Duration::from_secs(30),
            notification_timeout: Duration::from_secs(5),
            sse_reconnect: true,
            sse_reconnect_delay: Duration::from_secs(1),
            max_sse_reconnect_attempts: 5,
            session_recovery: true,
            max_sse_event_size: DEFAULT_MAX_SSE_EVENT_SIZE,
            max_response_body_size: DEFAULT_MAX_RESPONSE_BODY_SIZE,
            follow_cross_origin_redirects: false,
        }
    }
}

impl HttpClientConfig {
    /// Set a Bearer token for authentication.
    pub fn bearer_token(mut self, token: impl Into<String>) -> Self {
        self.headers.insert(
            "Authorization".to_string(),
            format!("Bearer {}", token.into()),
        );
        self
    }

    /// Set an API key using a custom header name.
    pub fn api_key_header(mut self, name: impl Into<String>, key: impl Into<String>) -> Self {
        self.headers.insert(name.into(), key.into());
        self
    }

    /// Set Basic authentication credentials.
    pub fn basic_auth(mut self, username: impl AsRef<str>, password: impl AsRef<str>) -> Self {
        use base64::Engine;
        let encoded = base64::engine::general_purpose::STANDARD.encode(format!(
            "{}:{}",
            username.as_ref(),
            password.as_ref()
        ));
        self.headers
            .insert("Authorization".to_string(), format!("Basic {}", encoded));
        self
    }

    /// Add a custom header.
    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.insert(name.into(), value.into());
        self
    }
}

/// Maximum redirect hops the custom redirect policy follows before failing,
/// matching reqwest's own default (see [`reqwest::redirect::Policy`]).
/// `Policy::custom` does not get that bound for free; it has to be checked
/// explicitly.
const MAX_REDIRECT_HOPS: usize = 10;

/// Cap on [`HttpClientTransport::pending_tools_lists`], so requests that never
/// get a response cannot grow it without bound. The oldest entry is dropped
/// first, and a response with no entry is treated as a first page.
const MAX_PENDING_TOOLS_LISTS: usize = 64;

/// Whether a redirect with this status is safe to follow for an MCP request.
///
/// Only `307` and `308` resend the request with its method and body. For
/// `301`, `302`, and `303` reqwest rewrites a `POST` into a bodyless `GET`, so
/// the JSON-RPC message would be dropped and the server would answer a request
/// it never received. The redirect policy cannot see the method, so this
/// applies to the SSE `GET` and the session `DELETE` too; the `initialize`
/// `POST` has to succeed before either is sent.
fn redirect_preserves_request(status: reqwest::StatusCode) -> bool {
    matches!(
        status,
        reqwest::StatusCode::TEMPORARY_REDIRECT | reqwest::StatusCode::PERMANENT_REDIRECT
    )
}

/// Whether a redirect from `original` (the request's starting URL) to
/// `target` (the `Location` it was just pointed at) should be followed.
///
/// Same-origin means matching scheme, host, and port, with each scheme's
/// default port substituted when a URL omits one. A downgrade from `https`
/// to any other scheme is refused unconditionally, since it would put
/// whatever headers are on the request on the wire in plaintext; that check
/// runs even when `allow_cross_origin` opts into following other origins.
///
/// Factored out of the `reqwest::redirect::Policy::custom` closure so it can
/// be unit-tested without standing up TLS.
fn should_follow_redirect(
    original: &reqwest::Url,
    target: &reqwest::Url,
    allow_cross_origin: bool,
) -> bool {
    if original.scheme() == "https" && target.scheme() != "https" {
        return false;
    }
    if allow_cross_origin {
        return true;
    }
    original.scheme() == target.scheme()
        && original.host_str() == target.host_str()
        && original.port_or_known_default() == target.port_or_known_default()
}

/// Build the `reqwest::Client` used for MCP requests, with a redirect policy
/// that keeps credentials (custom headers, `mcp-session-id`) from leaking to
/// a redirect target reqwest's own header stripping does not cover. See
/// [`HttpClientConfig::follow_cross_origin_redirects`].
fn build_client(allow_cross_origin_redirects: bool) -> reqwest::Client {
    let policy = reqwest::redirect::Policy::custom(move |attempt| {
        // Hand the 3xx response back instead of following it: the caller then
        // gets a plain non-success status (see `http_status_error`), and the
        // transport stays connected, unlike a policy error.
        if !redirect_preserves_request(attempt.status()) {
            return attempt.stop();
        }
        if attempt.previous().len() > MAX_REDIRECT_HOPS {
            return attempt.error("too many redirects");
        }
        // `previous()` holds every URL requested so far in this chain; the
        // first entry is the original request, never a redirect target.
        let Some(original) = attempt.previous().first() else {
            return attempt.follow();
        };
        if should_follow_redirect(original, attempt.url(), allow_cross_origin_redirects) {
            attempt.follow()
        } else {
            attempt.error(
                "redirect to a different origin was not followed; set \
                 HttpClientConfig::follow_cross_origin_redirects to allow it (an https-to-http \
                 downgrade is never followed)",
            )
        }
    });
    reqwest::Client::builder()
        .redirect(policy)
        .build()
        .expect("reqwest client with a custom redirect policy should always build")
}

/// Client transport for MCP servers over Streamable HTTP.
///
/// Connects to a remote MCP server using the Streamable HTTP transport
/// protocol. Manages session lifecycle (`mcp-session-id`), opens an SSE
/// stream for server-initiated messages, and sends client requests via
/// HTTP POST.
///
/// Transport-generated diagnostics omit URLs, raw HTTP error bodies, and
/// untrusted error details. They retain error categories and HTTP status codes.
/// MCP JSON-RPC errors and [`HttpStatusDetails`] remain protocol data and may
/// contain sensitive values; avoid logging them verbatim.
///
/// # How it works
///
/// The transport bridges HTTP's request/response model with the
/// `ClientTransport` trait's `send()`/`recv()` message-passing model:
///
/// - **`send()`** POSTs JSON-RPC messages to the server and queues the
///   response body into an internal channel for `recv()` to return.
/// - **`recv()`** reads from that channel, which also receives SSE events
///   from a background task.
///
/// After the `initialize` handshake establishes a session, an SSE stream
/// is automatically opened to receive server notifications and
/// server-initiated requests.
///
/// # Example
///
/// ```rust,no_run
/// use tower_mcp::client::{McpClient, HttpClientTransport};
///
/// # async fn example() -> Result<(), tower_mcp::BoxError> {
/// let transport = HttpClientTransport::new("http://localhost:3000");
/// let client = McpClient::connect(transport).await?;
///
/// let info = client.initialize("my-client", "1.0.0").await?;
/// let tools = client.list_tools().await?;
/// client.shutdown().await?;
/// # Ok(())
/// # }
/// ```
pub struct HttpClientTransport {
    /// The base URL of the MCP server endpoint.
    url: String,
    /// reqwest HTTP client (reused across requests).
    client: reqwest::Client,
    /// Session ID received from the server after `initialize`.
    session_id: Option<String>,
    /// Current protocol version, shared with the SSE listener for reconnects.
    protocol_version: watch::Sender<Option<String>>,
    /// Validated custom-header mappings learned from `tools/list`. Replaced
    /// by a first-page response and extended by later pages.
    tool_header_mappings: HashMap<String, Vec<CustomHeaderMapping>>,
    /// Outbound `tools/list` request ids on the 2026-07-28 path, each with
    /// whether it carried a `cursor`. The response frame names only the id, so
    /// this is how [`normalize_incoming_message`](Self::normalize_incoming_message)
    /// tells a later page from the first. Bounded by [`MAX_PENDING_TOOLS_LISTS`].
    pending_tools_lists: Vec<(serde_json::Value, bool)>,
    /// Channel receiver for incoming messages (POST responses + SSE events).
    incoming_rx: mpsc::Receiver<TransportEvent>,
    /// Channel sender used by `send()` to queue POST response bodies
    /// and cloned for the SSE background task.
    incoming_tx: mpsc::Sender<TransportEvent>,
    /// Handle to the SSE background task, if running.
    sse_task: Option<JoinHandle<std::result::Result<(), ListenerFailure>>>,
    /// An SSE failure held until the messages queued when it was observed
    /// have been delivered.
    pending_listener_failure: Option<PendingListenerFailure>,
    /// Set by the current listener when it ends with a failure, before
    /// `recv_event` has observed its outcome.
    listener_failed: Arc<AtomicBool>,
    /// The next listener is replacing one that reported an expired session.
    replacing_expired_listener: bool,
    /// In-flight POST response streams, keyed by their JSON-RPC request ID.
    ///
    /// Final `subscriptions/listen` requests stay here until cancelled or the
    /// server closes them. Other completed tasks are pruned on subsequent
    /// sends.
    request_tasks: HashMap<RequestId, JoinHandle<()>>,
    /// The id of the `initialize` request, which the spec forbids cancelling.
    initialize_request_id: Option<RequestId>,
    /// A result or error for the initialize request has arrived.
    initialize_reply_seen: bool,
    /// The initialize reply supplied the protocol version for this session.
    initialize_version_negotiated: bool,
    /// The last SSE event ID received, for stream resumption.
    last_event_id: Arc<RwLock<Option<String>>>,
    /// Server-requested retry delay from SSE `retry:` field.
    sse_retry_delay: Arc<RwLock<Option<Duration>>>,
    /// Signal to tell the SSE loop to close its current stream and reconnect.
    sse_reconnect_signal: Arc<Notify>,
    /// Whether the GET listener task is running, and so whether anything
    /// will act on `sse_reconnect_signal`. Set when the task starts, cleared
    /// by a guard when it ends for any reason (#1715).
    sse_listener_alive: Arc<AtomicBool>,
    /// Whether the transport is still connected.
    connected: Arc<AtomicBool>,
    /// Configuration options.
    config: HttpClientConfig,
    /// Dynamic token provider for OAuth or other token-based auth.
    #[cfg(feature = "oauth-client")]
    token_provider: Option<Arc<dyn TokenProvider>>,
    /// Runtime policy for insufficient-scope challenges.
    #[cfg(feature = "oauth-client")]
    scope_escalation: Option<ScopeEscalationRuntime>,
}

struct ListenerFailure {
    error: Error,
    disconnect: bool,
}

struct PendingListenerFailure {
    failure: ListenerFailure,
    queued: usize,
}

impl HttpClientTransport {
    /// Create a new HTTP client transport targeting the given URL.
    ///
    /// Uses default configuration. The URL should be the MCP server's
    /// Streamable HTTP endpoint (e.g., `http://localhost:3000`).
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use tower_mcp::client::HttpClientTransport;
    ///
    /// let transport = HttpClientTransport::new("http://localhost:3000");
    /// ```
    pub fn new(url: impl Into<String>) -> Self {
        Self::with_config(url, HttpClientConfig::default())
    }

    /// Create with custom configuration.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use tower_mcp::client::{HttpClientTransport, HttpClientConfig};
    /// use std::time::Duration;
    ///
    /// let config = HttpClientConfig {
    ///     request_timeout: Duration::from_secs(60),
    ///     sse_reconnect: false,
    ///     ..Default::default()
    /// };
    /// let transport = HttpClientTransport::with_config("http://localhost:3000", config);
    /// ```
    pub fn with_config(url: impl Into<String>, config: HttpClientConfig) -> Self {
        let (tx, rx) = mpsc::channel(config.channel_capacity);
        Self {
            url: url.into(),
            client: build_client(config.follow_cross_origin_redirects),
            session_id: None,
            protocol_version: watch::Sender::new(None),
            tool_header_mappings: HashMap::new(),
            pending_tools_lists: Vec::new(),
            incoming_rx: rx,
            incoming_tx: tx,
            sse_task: None,
            pending_listener_failure: None,
            listener_failed: Arc::new(AtomicBool::new(false)),
            replacing_expired_listener: false,
            request_tasks: HashMap::new(),
            initialize_request_id: None,
            initialize_reply_seen: false,
            initialize_version_negotiated: false,
            last_event_id: Arc::new(RwLock::new(None)),
            sse_retry_delay: Arc::new(RwLock::new(None)),
            sse_reconnect_signal: Arc::new(Notify::new()),
            sse_listener_alive: Arc::new(AtomicBool::new(false)),
            connected: Arc::new(AtomicBool::new(true)),
            config,
            #[cfg(feature = "oauth-client")]
            token_provider: None,
            #[cfg(feature = "oauth-client")]
            scope_escalation: None,
        }
    }

    /// Create with an existing `reqwest::Client`.
    ///
    /// Use this when you need custom TLS configuration, proxy settings,
    /// or connection pooling.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use tower_mcp::client::HttpClientTransport;
    ///
    /// let client = reqwest::Client::builder()
    ///     .danger_accept_invalid_certs(true) // for development
    ///     .build()
    ///     .unwrap();
    /// let transport = HttpClientTransport::with_client("https://mcp.example.com", client);
    /// ```
    pub fn with_client(url: impl Into<String>, client: reqwest::Client) -> Self {
        let config = HttpClientConfig::default();
        let (tx, rx) = mpsc::channel(config.channel_capacity);
        Self {
            url: url.into(),
            client,
            session_id: None,
            protocol_version: watch::Sender::new(None),
            tool_header_mappings: HashMap::new(),
            pending_tools_lists: Vec::new(),
            incoming_rx: rx,
            incoming_tx: tx,
            sse_task: None,
            pending_listener_failure: None,
            listener_failed: Arc::new(AtomicBool::new(false)),
            replacing_expired_listener: false,
            request_tasks: HashMap::new(),
            initialize_request_id: None,
            initialize_reply_seen: false,
            initialize_version_negotiated: false,
            last_event_id: Arc::new(RwLock::new(None)),
            sse_retry_delay: Arc::new(RwLock::new(None)),
            sse_reconnect_signal: Arc::new(Notify::new()),
            sse_listener_alive: Arc::new(AtomicBool::new(false)),
            connected: Arc::new(AtomicBool::new(true)),
            config,
            #[cfg(feature = "oauth-client")]
            token_provider: None,
            #[cfg(feature = "oauth-client")]
            scope_escalation: None,
        }
    }

    /// Set a Bearer token for `Authorization: Bearer <token>` authentication.
    ///
    /// The token is included on every HTTP request (POST and SSE GET).
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use tower_mcp::client::HttpClientTransport;
    ///
    /// let transport = HttpClientTransport::new("http://localhost:3000")
    ///     .bearer_token("sk-my-secret-token");
    /// ```
    pub fn bearer_token(mut self, token: impl Into<String>) -> Self {
        self.config.headers.insert(
            "Authorization".to_string(),
            format!("Bearer {}", token.into()),
        );
        self
    }

    /// Set an API key for authentication.
    ///
    /// Sends as `Authorization: Bearer <key>`. Use
    /// [`api_key_header`](Self::api_key_header) for a custom header name.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use tower_mcp::client::HttpClientTransport;
    ///
    /// let transport = HttpClientTransport::new("http://localhost:3000")
    ///     .api_key("sk-my-api-key");
    /// ```
    pub fn api_key(self, key: impl Into<String>) -> Self {
        self.bearer_token(key)
    }

    /// Set an API key using a custom header name.
    ///
    /// Sends the key as the raw header value (no `Bearer` prefix).
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use tower_mcp::client::HttpClientTransport;
    ///
    /// let transport = HttpClientTransport::new("http://localhost:3000")
    ///     .api_key_header("X-API-Key", "sk-my-api-key");
    /// ```
    pub fn api_key_header(mut self, name: impl Into<String>, key: impl Into<String>) -> Self {
        self.config.headers.insert(name.into(), key.into());
        self
    }

    /// Set Basic authentication credentials.
    ///
    /// Encodes `username:password` as Base64 and sends as
    /// `Authorization: Basic <encoded>`.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use tower_mcp::client::HttpClientTransport;
    ///
    /// let transport = HttpClientTransport::new("http://localhost:3000")
    ///     .basic_auth("admin", "secret");
    /// ```
    pub fn basic_auth(mut self, username: impl AsRef<str>, password: impl AsRef<str>) -> Self {
        use base64::Engine;
        let encoded = base64::engine::general_purpose::STANDARD.encode(format!(
            "{}:{}",
            username.as_ref(),
            password.as_ref()
        ));
        self.config
            .headers
            .insert("Authorization".to_string(), format!("Basic {}", encoded));
        self
    }

    /// Add a custom header to every request.
    ///
    /// Can be called multiple times to add multiple headers.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use tower_mcp::client::HttpClientTransport;
    ///
    /// let transport = HttpClientTransport::new("http://localhost:3000")
    ///     .header("X-Custom-Header", "my-value")
    ///     .header("X-Request-Source", "my-app");
    /// ```
    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.config.headers.insert(name.into(), value.into());
        self
    }

    /// Disable automatic session recovery.
    ///
    /// By default, if the server returns a session expired error (HTTP 404
    /// with session ID or JSON-RPC -32005), the client will automatically
    /// re-initialize. A request rejected by the server can then be retried.
    /// If the listener reports expiry, requests already in flight fail
    /// because the server may have executed them. Disabling recovery
    /// surfaces the expiry without establishing a replacement session.
    pub fn disable_session_recovery(mut self) -> Self {
        self.config.session_recovery = false;
        self
    }

    /// Set a dynamic token provider for authentication.
    ///
    /// The provider's [`TokenProvider::get_token()`] is called before each
    /// HTTP request, and the returned token is sent as `Authorization: Bearer <token>`.
    /// This overrides any static `Authorization` header set via [`bearer_token()`](Self::bearer_token)
    /// or [`basic_auth()`](Self::basic_auth).
    ///
    /// Use [`OAuthClientCredentials`](super::OAuthClientCredentials) for
    /// OAuth 2.0 Client Credentials grants, or implement [`TokenProvider`]
    /// for custom token acquisition logic.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use tower_mcp::client::{HttpClientTransport, OAuthClientCredentials};
    ///
    /// # fn example() -> Result<(), tower_mcp::BoxError> {
    /// let provider = OAuthClientCredentials::builder()
    ///     .client_id("my-client")
    ///     .client_secret("my-secret")
    ///     .token_endpoint("https://auth.example.com/token")
    ///     .resource("http://localhost:3000")
    ///     .build()?;
    ///
    /// let transport = HttpClientTransport::new("http://localhost:3000")
    ///     .with_token_provider(provider);
    /// # Ok(())
    /// # }
    /// ```
    #[cfg(feature = "oauth-client")]
    pub fn with_token_provider(mut self, provider: impl TokenProvider) -> Self {
        self.token_provider = Some(Arc::new(provider));
        self.scope_escalation = None;
        self
    }

    /// Set a token provider with bounded runtime scope escalation.
    ///
    /// When an MCP operation receives an HTTP 403 Bearer challenge with
    /// `error="insufficient_scope"`, the transport unions the challenged
    /// scopes with the scopes already tracked by `config`, invokes
    /// [`OAuthScopeEscalationHandler::reauthorize`], asks the provider for a
    /// fresh token, and retries the same operation. Reauthorization is
    /// serialized across concurrent requests, and each operation is bounded
    /// by [`OAuthScopeEscalationConfig::maximum_attempts`].
    ///
    /// The provider and handler are the same value so the handler can update
    /// the token returned by [`TokenProvider::get_token`].
    #[cfg(feature = "oauth-client")]
    pub fn with_scope_aware_token_provider<P>(
        mut self,
        provider: P,
        config: OAuthScopeEscalationConfig,
    ) -> Self
    where
        P: TokenProvider + OAuthScopeEscalationHandler,
    {
        let provider = Arc::new(provider);
        self.token_provider = Some(provider.clone());
        self.scope_escalation = Some(ScopeEscalationRuntime::new(provider, config));
        self
    }

    fn outgoing_custom_headers(&self, parsed: &serde_json::Value) -> Vec<(String, String)> {
        if parsed.get("method").and_then(serde_json::Value::as_str) != Some("tools/call") {
            return Vec::new();
        }
        let Some(params) = parsed.get("params") else {
            return Vec::new();
        };
        let Some(name) = params.get("name").and_then(serde_json::Value::as_str) else {
            return Vec::new();
        };
        let Some(mappings) = self.tool_header_mappings.get(name) else {
            return Vec::new();
        };
        let arguments = params.get("arguments").unwrap_or(&serde_json::Value::Null);

        mappings
            .iter()
            .filter_map(|mapping| {
                let value = value_at_property_path(arguments, &mapping.property_path)?;
                if value.is_null() {
                    return None;
                }
                let rendered = json_value_to_header_string(value)?;
                Some((
                    format!("{MCP_PARAM_HEADER_PREFIX}{}", mapping.suffix),
                    encode_header_value(&rendered),
                ))
            })
            .collect()
    }

    fn capture_initialize_reply(&mut self, parsed: &serde_json::Value) -> bool {
        let Some(expected) = self.initialize_request_id.as_ref() else {
            return false;
        };
        if self.initialize_reply_seen
            || parsed.get("method").is_some()
            || (parsed.get("result").is_none() && parsed.get("error").is_none())
            || !super::parse_request_id(parsed)
                .is_some_and(|actual| super::request_ids_match(&actual, expected))
        {
            return false;
        }

        self.initialize_reply_seen = true;
        if parsed.get("error").is_none()
            && let Some(version) = parsed
                .pointer("/result/protocolVersion")
                .and_then(serde_json::Value::as_str)
            && super::accepts_initialize_answer(&crate::ProtocolSupport::stable(), version)
        {
            self.protocol_version.send_replace(Some(version.to_owned()));
            self.initialize_version_negotiated = true;
        }
        true
    }

    fn normalize_incoming_message(&mut self, message: String) -> String {
        let is_modern = self.protocol_version.borrow().as_deref()
            == Some(crate::protocol::PROTOCOL_VERSION_2026_07_28);
        if !is_modern && (self.initialize_request_id.is_none() || self.initialize_reply_seen) {
            return message;
        }
        let Ok(mut parsed) = serde_json::from_str::<serde_json::Value>(&message) else {
            return message;
        };
        if self.capture_initialize_reply(&parsed) || !is_modern {
            return message;
        }
        // The server says the tool set changed, so every learned mapping is
        // suspect. The client re-lists from the first page next.
        if parsed.get("method").and_then(serde_json::Value::as_str)
            == Some("notifications/tools/list_changed")
        {
            self.tool_header_mappings.clear();
            return message;
        }
        // Take the recorded outbound request, if any, even for a frame that
        // carries no tools (an error), so the entry does not linger.
        let later_page = parsed
            .get("id")
            .and_then(|id| {
                let index = self
                    .pending_tools_lists
                    .iter()
                    .position(|(pending, _)| json_request_ids_match(pending, id))?;
                Some(self.pending_tools_lists.remove(index).1)
            })
            .unwrap_or(false);
        let Some(tools) = parsed
            .get_mut("result")
            .and_then(|result| result.get_mut("tools"))
            .and_then(serde_json::Value::as_array_mut)
        else {
            return message;
        };

        // `list_all_tools` pages, and a later page must add to the mappings
        // of the earlier ones rather than replace them: a call to a tool from
        // page one still has to mirror its `Mcp-Param-*` headers.
        if !later_page {
            self.tool_header_mappings.clear();
        }
        tools.retain(|tool| {
            let Some(name) = tool.get("name").and_then(serde_json::Value::as_str) else {
                return false;
            };
            let Some(schema) = tool.get("inputSchema") else {
                return false;
            };
            match custom_header_mappings(schema) {
                Ok(mappings) => {
                    self.tool_header_mappings.insert(name.to_string(), mappings);
                    true
                }
                Err(error) => {
                    tracing::warn!(tool = %name, %error, "Excluding tool with invalid x-mcp-header annotations");
                    false
                }
            }
        });

        parsed.to_string()
    }

    /// Queue a frame for [`recv`](ClientTransport::recv).
    async fn queue_incoming(&self, frame: TransportEvent) -> Result<()> {
        self.incoming_tx
            .send(frame)
            .await
            .map_err(|_| Error::Transport("Internal channel closed".to_string()))
    }

    /// Start the SSE background stream after session is established.
    fn start_sse_stream(&mut self) {
        self.pending_listener_failure = None;
        let url = self.url.clone();
        let client = self.client.clone();
        let session_id = self.session_id.clone().unwrap();
        let protocol_version = self.protocol_version.subscribe();
        let tx = self.incoming_tx.clone();
        let last_event_id = self.last_event_id.clone();
        let sse_retry_delay = self.sse_retry_delay.clone();
        let reconnect_signal = self.sse_reconnect_signal.clone();
        let connected = self.connected.clone();
        let config = self.config.clone();
        #[cfg(feature = "oauth-client")]
        let token_provider = self.token_provider.clone();

        let replacement = std::mem::take(&mut self.replacing_expired_listener);
        let alive = ListenerAliveGuard::new(self.sse_listener_alive.clone());
        self.spawn_listener(async move {
            let _alive = alive;
            sse_stream_loop(SseLoopParams {
                url,
                client,
                session_id,
                replacement,
                protocol_version,
                tx,
                last_event_id,
                sse_retry_delay,
                reconnect_signal,
                connected,
                config,
                #[cfg(feature = "oauth-client")]
                token_provider,
            })
            .await
        });
    }

    /// Run `listener` as the session's GET listener.
    ///
    /// A failure is flagged the moment the listener ends, so
    /// [`has_pending_session_failure`](ClientTransport::has_pending_session_failure)
    /// reports it before `recv_event` has polled the task. Everything the
    /// listener received is already in the queue by then.
    fn spawn_listener(
        &mut self,
        listener: impl Future<Output = std::result::Result<(), ListenerFailure>> + Send + 'static,
    ) {
        let failed = Arc::new(AtomicBool::new(false));
        self.listener_failed = failed.clone();
        self.sse_task = Some(tokio::spawn(async move {
            let outcome = listener.await;
            if outcome.is_err() {
                failed.store(true, Ordering::Release);
            }
            outcome
        }));
    }
}

fn value_at_property_path<'a>(
    root: &'a serde_json::Value,
    path: &[String],
) -> Option<&'a serde_json::Value> {
    path.iter().try_fold(root, |value, key| value.get(key))
}

fn json_value_to_header_string(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(value) => Some(value.clone()),
        serde_json::Value::Number(value) => Some(value.to_string()),
        serde_json::Value::Bool(value) => Some(value.to_string()),
        serde_json::Value::Null | serde_json::Value::Array(_) | serde_json::Value::Object(_) => {
            None
        }
    }
}

fn encode_header_value(value: &str) -> String {
    let unsafe_for_header =
        value.trim() != value || value.bytes().any(|byte| !(0x20..=0x7e).contains(&byte));
    if unsafe_for_header {
        format!(
            "{BASE64_SENTINEL_PREFIX}{}{BASE64_SENTINEL_SUFFIX}",
            base64::engine::general_purpose::STANDARD.encode(value)
        )
    } else {
        value.to_string()
    }
}

#[cfg(feature = "oauth-client")]
fn bearer_headers(token: &str) -> std::result::Result<reqwest::header::HeaderMap, String> {
    let value = reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))
        .map_err(|_| "token provider returned an invalid bearer token".to_string())?;
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(reqwest::header::AUTHORIZATION, value);
    // RequestBuilder::header appends, which can leave a stale Authorization
    // value in front of the fresh token. Supplying a HeaderMap replaces the
    // existing value instead.
    Ok(headers)
}

fn is_jsonrpc_error_response(value: &serde_json::Value) -> bool {
    value.get("error").is_some_and(serde_json::Value::is_object)
        && value.pointer("/error/code").is_some()
        && value.pointer("/error/message").is_some()
}

/// A request that could not be sent, or whose response never arrived.
///
/// It carries only the redacted message for the request's error frame. It
/// deliberately has no "connection failed" flag: no send failure marks the
/// transport disconnected (#1713); the background request task in
/// `HttpClientTransport::send` explains why.
struct HttpRequestSendError {
    message: String,
    /// Whether the request reached the server (#1730).
    delivery: Delivery,
}

// Neither Display, Debug, nor a source chain is safe: reqwest carries the URL,
// and a custom redirect error can quote an entirely different URL.
fn request_error_message(error: &reqwest::Error) -> String {
    let category = if error.is_connect() && error.is_timeout() {
        // A connect timeout (set on a client passed to `with_client`) is a
        // connect failure first, like a refused connect below.
        "connection timed out"
    } else if error.is_timeout() {
        "timeout"
    } else if error.is_redirect() {
        "redirect rejected (check redirect policy)"
    } else if error.is_connect() {
        "connection failed"
    } else if error.is_builder() {
        "invalid request configuration"
    } else if error.is_body() {
        "response body I/O failed"
    } else if error.is_decode() {
        "response decoding failed"
    } else {
        "request failed"
    };
    match error.status() {
        Some(status) => format!("HTTP request failed: {category} (HTTP {status})"),
        None => format!("HTTP request failed: {category}"),
    }
}

/// Whether a request that failed in `send` reached the server (#1730).
///
/// Only a failure before the connection carried the request is provably
/// unsent: a refused or timed-out connect (including DNS), or a request
/// that could not be built. hyper's pool already resends a request it never
/// started on a reused connection, so any other send failure that reaches
/// here may have been written. A rejected redirect means the server answered
/// with a 3xx, which does not process the request.
fn send_error_delivery(error: &reqwest::Error) -> Delivery {
    if error.is_connect() || error.is_builder() {
        Delivery::NotSent
    } else if error.is_redirect() {
        Delivery::Rejected
    } else {
        Delivery::Unknown
    }
}

/// How a status-only HTTP error leaves its request (#1730).
///
/// A 4xx, 501, or 503 says the request was not processed. A 500 may come
/// from a handler that ran and then failed, and a 502 or 504 from a gateway
/// that forwarded the request before the upstream failed, so those, and any
/// other 5xx, leave the outcome open.
fn status_delivery(status: reqwest::StatusCode) -> Delivery {
    match status.as_u16() {
        400..=499 | 501 | 503 => Delivery::Rejected,
        _ => Delivery::Unknown,
    }
}

impl HttpRequestSendError {
    fn request(error: reqwest::Error) -> Self {
        Self {
            message: request_error_message(&error),
            delivery: send_error_delivery(&error),
        }
    }

    #[cfg(feature = "oauth-client")]
    fn oauth(_error: OAuthClientError) -> Self {
        Self {
            message: "OAuth token acquisition failed".to_string(),
            // No token, so this attempt was never sent. An earlier attempt
            // the server answered with 401 was not processed either.
            delivery: Delivery::NotSent,
        }
    }
}

#[cfg(not(feature = "oauth-client"))]
async fn send_http_request(
    request: reqwest::RequestBuilder,
    resource: &str,
    operation: &str,
) -> std::result::Result<reqwest::Response, HttpRequestSendError> {
    let _ = (resource, operation);
    request.send().await.map_err(HttpRequestSendError::request)
}

#[cfg(feature = "oauth-client")]
async fn send_http_request(
    mut request: reqwest::RequestBuilder,
    resource: &str,
    operation: &str,
    token_provider: Option<Arc<dyn TokenProvider>>,
    scope_escalation: Option<ScopeEscalationRuntime>,
    initial_scope_revision: usize,
) -> std::result::Result<reqwest::Response, HttpRequestSendError> {
    let mut observed_revision = initial_scope_revision;
    let mut attempts = 0;
    // Bounded separately from scope escalation, and at one. The two are
    // different failures: a scope challenge names what to ask for and can
    // legitimately step up more than once, while a rejected token has exactly
    // one remedy, and repeating it against a server that keeps saying no is a
    // retry loop rather than a recovery (#1370).
    let mut reauthenticated = false;

    loop {
        let retry_request = request.try_clone();

        let response = request
            .send()
            .await
            .map_err(HttpRequestSendError::request)?;

        // A 401 says the token was rejected whatever the provider's cache
        // believes, so the cached value is discarded before asking for
        // another. Anything without a Bearer challenge is left alone: a bare
        // 401 is the caller's to handle.
        if response.status() == reqwest::StatusCode::UNAUTHORIZED
            && !reauthenticated
            && bearer_challenge(response.headers()).is_some()
            && let Some(provider) = token_provider.as_ref()
            // Cloned rather than taken: the scope-escalation path below needs
            // the original if this branch does not fire.
            && let Some(reauth_request) = retry_request.as_ref().and_then(|r| r.try_clone())
        {
            reauthenticated = true;
            provider.invalidate().await;
            let token = provider
                .get_token()
                .await
                .map_err(HttpRequestSendError::oauth)?;
            let headers = bearer_headers(&token).map_err(|message| {
                HttpRequestSendError::oauth(OAuthClientError::ScopeEscalation(message))
            })?;
            request = reauth_request.headers(headers);
            continue;
        }

        let challenge = if response.status() == reqwest::StatusCode::FORBIDDEN {
            scope_challenge(response.headers())
        } else {
            None
        };
        let Some(challenge) = challenge else {
            return Ok(response);
        };
        let (Some(runtime), Some(provider), Some(mut retry_request)) = (
            scope_escalation.as_ref(),
            token_provider.as_ref(),
            retry_request,
        ) else {
            return Ok(response);
        };
        if attempts >= runtime.max_attempts {
            return Ok(response);
        }

        attempts += 1;
        let decision = runtime
            .respond_to_challenge(challenge, resource, operation, attempts, observed_revision)
            .await
            .map_err(HttpRequestSendError::oauth)?;
        observed_revision = decision.revision;

        let token = provider
            .get_token()
            .await
            .map_err(HttpRequestSendError::oauth)?;
        let headers = bearer_headers(&token).map_err(|message| {
            HttpRequestSendError::oauth(OAuthClientError::ScopeEscalation(message))
        })?;
        retry_request = retry_request.headers(headers);
        request = retry_request;
    }
}

#[cfg(feature = "oauth-client")]
fn scope_challenge(headers: &reqwest::header::HeaderMap) -> Option<OAuthScopeChallenge> {
    headers
        .get_all(reqwest::header::WWW_AUTHENTICATE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find_map(OAuthScopeChallenge::from_www_authenticate)
}

/// Whether the response carries any Bearer challenge at all.
///
/// Wider than [`scope_challenge`], deliberately. That one accepts only
/// `insufficient_scope` with scopes attached, because a scope escalation needs
/// to know what to ask for. A `401` names no scopes and often no error code
/// either, and the remedy does not depend on which: the token was rejected, so
/// fetch another. Requiring a challenge at all is what separates "the server
/// is asking for authentication" from a bare `401` that some intermediary
/// produced, which is not ours to retry (#1370).
#[cfg(feature = "oauth-client")]
fn bearer_challenge(headers: &reqwest::header::HeaderMap) -> Option<OAuthBearerChallenge> {
    headers
        .get_all(reqwest::header::WWW_AUTHENTICATE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find_map(OAuthBearerChallenge::from_www_authenticate)
}

fn http_status_error(status: reqwest::StatusCode, headers: &reqwest::header::HeaderMap) -> String {
    #[cfg(feature = "oauth-client")]
    if scope_challenge(headers).is_some() {
        return format!("server returned HTTP {status}: insufficient_scope");
    }

    // A 401 that reached here survived the re-authentication retry, so the
    // replacement token was rejected too. Keep known RFC 6750 error codes,
    // but never echo descriptions, scope values, or metadata URLs into logs.
    // The original challenge remains in structured status data.
    #[cfg(feature = "oauth-client")]
    if let Some(challenge) = bearer_challenge(headers) {
        let detail = match challenge.error.as_deref() {
            Some("invalid_request") => "invalid_request",
            Some("invalid_token") => "invalid_token",
            Some("insufficient_scope") => "insufficient_scope",
            _ => "authentication rejected",
        };
        return format!("server returned HTTP {status}: {detail}");
    }

    #[cfg(not(feature = "oauth-client"))]
    let _ = headers;
    // A 301/302/303 reaches here because the redirect policy declines to
    // follow it. Only that is reported: the `Location` is a URL, which
    // diagnostics leave out.
    if matches!(
        status,
        reqwest::StatusCode::MOVED_PERMANENTLY
            | reqwest::StatusCode::FOUND
            | reqwest::StatusCode::SEE_OTHER
    ) {
        return format!(
            "server returned HTTP {status}: redirect not followed (only 307 and 308 keep \
             the request body; use the final URL)"
        );
    }
    format!("server returned HTTP {status}")
}

/// Why [`read_bounded_body`] failed to produce a body.
enum BoundedBodyError {
    /// The body exceeded the configured limit, caught either from a
    /// declared `Content-Length` or while streaming. The connection itself
    /// is fine: only this one response was oversized.
    TooLarge(String),
    /// The underlying HTTP stream failed while reading the body.
    Io(reqwest::Error),
}

/// Read a non-SSE response body, rejecting it once its size exceeds
/// `limit` instead of buffering an unbounded amount of memory.
///
/// Checks `Content-Length` up front so a body that declares itself too
/// large is rejected before a byte is read, then streams and counts bytes
/// so a chunked body (or one served with `Connection: close` and no
/// declared length) is bounded too. Decoded as UTF-8 lossily once the whole
/// body is in, the same way the SSE parser decodes each complete line
/// (`String::from_utf8_lossy`), so a chunk boundary never splits a code point.
async fn read_bounded_body(
    response: reqwest::Response,
    limit: usize,
) -> std::result::Result<String, BoundedBodyError> {
    if let Some(len) = response.content_length()
        && len > limit as u64
    {
        return Err(BoundedBodyError::TooLarge(format!(
            "response body of {len} bytes exceeds the {limit}-byte limit"
        )));
    }

    use futures::StreamExt;
    let mut stream = response.bytes_stream();
    let mut buf = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(BoundedBodyError::Io)?;
        buf.extend_from_slice(&chunk);
        if buf.len() > limit {
            return Err(BoundedBodyError::TooLarge(format!(
                "response body exceeds the {limit}-byte limit"
            )));
        }
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Maximum bytes read for an HTTP error body before truncating it.
///
/// Error bodies are read to recognize MCP JSON-RPC error frames. An oversized
/// or unrecognized body falls back to status-only diagnostics; raw bodies are
/// never quoted in transport-generated errors or logs.
const MAX_ERROR_BODY_SIZE: usize = 64 * 1024;

/// A non-2xx response body as [`read_error_body`] collected it.
///
/// Only a [`Complete`](Self::Complete) body may be decoded as a JSON-RPC
/// error. A prefix of a longer document can be valid JSON on its own (a
/// matching-id error padded out to the limit, then garbage), and a body that
/// stopped early is not what the server sent, so neither carries protocol
/// meaning (#1647).
#[derive(Debug, PartialEq, Eq)]
enum ErrorBody {
    /// The whole body: its end was observed within the limit.
    Complete(String),
    /// The first `limit` bytes of a body that is longer, or whose end had
    /// not been observed when the limit was reached. A diagnostic prefix
    /// only, never decoded and never quoted.
    Truncated(Vec<u8>),
    /// Reading failed before the body ended.
    ReadFailed,
}

impl ErrorBody {
    /// The body decoded as a JSON-RPC error response, when it is complete
    /// and is one.
    fn jsonrpc_error(&self) -> Option<serde_json::Value> {
        match self {
            Self::Complete(body) => serde_json::from_str::<serde_json::Value>(body)
                .ok()
                .filter(is_jsonrpc_error_response),
            Self::Truncated(prefix) => {
                tracing::debug!(
                    retained_bytes = prefix.len(),
                    "HTTP error body reached the diagnostic limit; not decoded as JSON-RPC"
                );
                None
            }
            Self::ReadFailed => {
                tracing::debug!("HTTP error body could not be read; not decoded as JSON-RPC");
                None
            }
        }
    }
}

/// Read a non-2xx response body, keeping at most [`MAX_ERROR_BODY_SIZE`]
/// bytes and never failing the request over it.
async fn read_error_body(response: reqwest::Response) -> ErrorBody {
    read_error_body_limited(response, MAX_ERROR_BODY_SIZE).await
}

/// [`read_error_body`] with the limit as a parameter.
///
/// Reading stops as soon as the buffer reaches `limit`. At that point the
/// body counts as complete only when `Content-Length` declares exactly that
/// length; otherwise it is a truncated prefix. The reader never waits for an
/// end of body or another chunk once the limit is reached, so a server that
/// streams a diagnostic without end cannot hold the request open.
async fn read_error_body_limited(response: reqwest::Response, limit: usize) -> ErrorBody {
    use futures::StreamExt;
    let declared_len = response.content_length();
    let mut stream = response.bytes_stream();
    let mut buf = Vec::new();
    while let Some(chunk) = stream.next().await {
        let Ok(chunk) = chunk else {
            return ErrorBody::ReadFailed;
        };
        let room = limit - buf.len();
        if chunk.len() > room {
            buf.extend_from_slice(&chunk[..room]);
            return ErrorBody::Truncated(buf);
        }
        buf.extend_from_slice(&chunk);
        if buf.len() == limit {
            return if declared_len == Some(limit as u64) {
                ErrorBody::Complete(String::from_utf8_lossy(&buf).into_owned())
            } else {
                ErrorBody::Truncated(buf)
            };
        }
    }
    ErrorBody::Complete(String::from_utf8_lossy(&buf).into_owned())
}

fn operation_label(parsed: Option<&serde_json::Value>) -> String {
    let Some(method) = parsed
        .and_then(|value| value.get("method"))
        .and_then(serde_json::Value::as_str)
    else {
        return "unknown".to_string();
    };
    let target = match method {
        "tools/call" | "prompts/get" => parsed
            .and_then(|value| value.pointer("/params/name"))
            .and_then(serde_json::Value::as_str),
        "resources/read" => parsed
            .and_then(|value| value.pointer("/params/uri"))
            .and_then(serde_json::Value::as_str),
        "tasks/get" | "tasks/update" | "tasks/cancel" => parsed
            .and_then(|value| value.pointer("/params/taskId"))
            .and_then(serde_json::Value::as_str),
        _ => None,
    };
    match target {
        Some(target) => format!("{method}:{target}"),
        None => method.to_string(),
    }
}

#[async_trait]
impl ClientTransport for HttpClientTransport {
    async fn send(&mut self, message: &str) -> Result<()> {
        if !self.connected.load(Ordering::Acquire) {
            return Err(Error::Transport("Transport closed".to_string()));
        }
        // Notifications (frames without an `id`) are awaited inline (below) to
        // keep `notifications/initialized` ordered before the first request
        // (#967). That inline await blocks the whole message loop, so it must
        // be bounded independently: a server that stalls the notification's
        // 202 (observed: a multi-instance server holding the POST for the full
        // request timeout) would otherwise freeze the client with no output.
        let parsed_message = serde_json::from_str::<serde_json::Value>(message).ok();
        let is_notification = parsed_message
            .as_ref()
            .map(|v| v.get("id").is_none())
            .unwrap_or(false);
        let method = parsed_message
            .as_ref()
            .and_then(|value| value.get("method"))
            .and_then(serde_json::Value::as_str);
        // Only a request (a frame with both `method` and `id`) is owed a
        // response. The client's replies to server requests also pass through
        // here, and must not have error frames injected on their behalf.
        let reply_id = parsed_message
            .as_ref()
            .filter(|value| value.get("method").is_some())
            .and_then(|value| value.get("id"))
            .cloned();
        let operation = operation_label(parsed_message.as_ref());
        if method == Some("initialize") {
            self.initialize_request_id = reply_id
                .clone()
                .and_then(|value| serde_json::from_value(value).ok());
            self.initialize_reply_seen = false;
            self.initialize_version_negotiated = false;
        }
        let outbound_version = parsed_message
            .as_ref()
            .and_then(|value| {
                value.pointer("/params/_meta/io.modelcontextprotocol~1protocolVersion")
            })
            .and_then(serde_json::Value::as_str)
            .map(str::to_string);
        let is_modern_request =
            outbound_version.as_deref() == Some(crate::protocol::PROTOCOL_VERSION_2026_07_28);
        if is_modern_request {
            self.initialize_request_id = None;
            self.initialize_reply_seen = false;
            self.initialize_version_negotiated = false;
            // Final requests are sessionless even when a transitional peer
            // incorrectly returns a legacy session header from discovery.
            self.session_id = None;
            self.pending_listener_failure = None;
            if let Some(listener) = self.sse_task.take() {
                listener.abort();
                self.protocol_version = watch::Sender::new(outbound_version.clone());
            } else {
                self.protocol_version.send_replace(outbound_version.clone());
            }
        }
        if is_modern_request
            && method == Some("tools/list")
            && let Some(id) = reply_id.as_ref()
        {
            let has_cursor = parsed_message
                .as_ref()
                .and_then(|value| value.pointer("/params/cursor"))
                .is_some_and(|cursor| !cursor.is_null());
            if self.pending_tools_lists.len() >= MAX_PENDING_TOOLS_LISTS {
                self.pending_tools_lists.remove(0);
            }
            self.pending_tools_lists.push((id.clone(), has_cursor));
        }
        let timeout = if is_notification {
            self.config
                .notification_timeout
                .min(self.config.request_timeout)
        } else {
            self.config.request_timeout
        };

        // Build request with headers
        let mut request = self
            .client
            .post(&self.url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream");
        // A subscription is intentionally long-lived; its handle owns the
        // timeout/cancellation decision. Every ordinary request remains
        // bounded by the configured request timeout.
        if method != Some("subscriptions/listen") {
            request = request.timeout(timeout);
        }

        if !is_modern_request && let Some(ref session_id) = self.session_id {
            request = request.header("mcp-session-id", session_id);
        }

        if let Some(version) = outbound_version
            .as_ref()
            .or(self.protocol_version.borrow().as_ref())
        {
            request = request.header("mcp-protocol-version", version);
        }

        if let Some(method) = method {
            request = request.header(MCP_METHOD_HEADER, method);
            let name = match method {
                "tools/call" | "prompts/get" => parsed_message
                    .as_ref()
                    .and_then(|value| value.pointer("/params/name"))
                    .and_then(serde_json::Value::as_str),
                "resources/read" => parsed_message
                    .as_ref()
                    .and_then(|value| value.pointer("/params/uri"))
                    .and_then(serde_json::Value::as_str),
                "tasks/get" | "tasks/update" | "tasks/cancel" => parsed_message
                    .as_ref()
                    .and_then(|value| value.pointer("/params/taskId"))
                    .and_then(serde_json::Value::as_str),
                _ => None,
            };
            if let Some(name) = name {
                request = request.header(MCP_NAME_HEADER, name);
            }
        }

        if let Some(parsed) = parsed_message.as_ref() {
            for (name, value) in self.outgoing_custom_headers(parsed) {
                request = request.header(name, value);
            }
        }

        for (key, value) in &self.config.headers {
            request = request.header(key.as_str(), value.as_str());
        }

        #[cfg(feature = "oauth-client")]
        let initial_scope_revision = match &self.scope_escalation {
            Some(runtime) => runtime.state.lock().await.revision,
            None => 0,
        };

        // Dynamic token provider overrides static Authorization header
        #[cfg(feature = "oauth-client")]
        if let Some(ref provider) = self.token_provider {
            let token = provider
                .get_token()
                .await
                .map_err(|_| Error::Transport("Token provider failed".to_string()))?;
            request = request.headers(bearer_headers(&token).map_err(Error::Transport)?);
        }

        let request = request.body(message.to_string());

        // Notifications are awaited inline (bounded above) even after session
        // establishment, so `notifications/initialized` reaches the server
        // ahead of the first request rather than racing it on a pooled
        // connection, which strict servers rejected (#967).
        //
        // After session is established, send requests in a background task
        // so the message loop can continue processing incoming SSE messages.
        // This prevents a deadlock when the server blocks on a
        // bidirectional request (sampling/elicitation) that requires the
        // client to handle a request on the originating POST response stream.
        if !is_notification && (self.session_id.is_some() || is_modern_request) {
            let tx = self.incoming_tx.clone();
            // The caller is parked on this request id in the message loop's
            // correlation map. Every failure branch below delivers a frame
            // carrying it, so a background POST that dies (network error,
            // timeout, HTTP error, empty body, response stream closed early)
            // wakes the caller with an error instead of hanging it forever.
            //
            // A response (the client's reply to a server-initiated request)
            // also takes this path, to keep the message loop non-blocking
            // (#967), but `reply_id` is `None` for it: it is not tracked in
            // `request_tasks` below, and its failure branches log instead of
            // injecting an error frame, since the id belongs to the server's
            // request, not one of ours (#1466).
            let request_id = reply_id
                .clone()
                .and_then(|value| serde_json::from_value(value).ok());
            let is_subscription = method == Some("subscriptions/listen");
            // Whether this request carried `Mcp-Session-Id`: a 404 then means
            // the session expired (#1556). A 2026-07-28 request is sessionless,
            // and there a 404 is an ordinary status (an unknown method answers
            // 404 with -32601).
            let session_expiry_on_404 = !is_modern_request
                && self.session_id.is_some()
                && self.config.session_recovery
                && reply_id.is_some();
            let reply_id = reply_id.clone();
            let connected = self.connected.clone();
            let last_event_id = self.last_event_id.clone();
            let sse_retry_delay = self.sse_retry_delay.clone();
            let sse_reconnect_signal = self.sse_reconnect_signal.clone();
            let sse_listener_alive = self.sse_listener_alive.clone();
            let max_sse_event_size = self.config.max_sse_event_size;
            let max_response_body_size = self.config.max_response_body_size;
            let request_resource = self.url.clone();
            #[cfg(feature = "oauth-client")]
            let token_provider = self.token_provider.clone();
            #[cfg(feature = "oauth-client")]
            let scope_escalation = self.scope_escalation.clone();
            self.request_tasks.retain(|_, task| !task.is_finished());
            let task = tokio::spawn(async move {
                let response_result = send_http_request(
                    request,
                    &request_resource,
                    &operation,
                    #[cfg(feature = "oauth-client")]
                    token_provider,
                    #[cfg(feature = "oauth-client")]
                    scope_escalation,
                    #[cfg(feature = "oauth-client")]
                    initial_scope_revision,
                )
                .await;
                let response = match response_result {
                    Ok(r) => r,
                    Err(e) => {
                        // This request failed, and only this request: its
                        // caller gets the error frame, and the transport stays
                        // connected whatever the cause (a refused or timed-out
                        // connect, a pooled keep-alive connection the server
                        // had just closed, a timeout, a rejected redirect).
                        //
                        // Each POST is independent and opens or reuses its own
                        // connection, so the next one may well succeed. On
                        // 2026-07-28 requests are sessionless. On 2025-11-25
                        // the session lives in `Mcp-Session-Id`, not in any TCP
                        // connection; if the server has dropped it, the next
                        // request gets a 404 and session recovery takes over.
                        // A disconnect, by contrast, is permanent (nothing sets
                        // `connected` back), so latching it here would let one
                        // transient failure outlive its cause (#1713).
                        //
                        // The caller still sees what kind of failure it was:
                        // a connect failure reads "connection failed" or
                        // "connection timed out", which a consumer can treat
                        // as a cue to reconnect. Liveness stays with the paths
                        // that own it: `close()`, the SSE listener, and
                        // `status_ends_transport`.
                        tracing::error!(error = %e.message, "Background HTTP request failed");
                        if let Some(id) = &reply_id {
                            let _ = tx
                                .send(failed_request_with(id, &e.message, e.delivery))
                                .await;
                        }
                        return;
                    }
                };

                let status = response.status();

                // 202 Accepted acknowledges a notification or a reply, never a
                // request, which is owed a JSON-RPC response.
                if status == reqwest::StatusCode::ACCEPTED {
                    if let Some(id) = &reply_id {
                        let _ = tx.send(failed_request(id, ACCEPTED_WITHOUT_RESPONSE)).await;
                    }
                    return;
                }

                if !status.is_success() {
                    let status_error = http_status_error(status, response.headers());
                    let retry_after = retry_after_header(response.headers());
                    let www_authenticate = www_authenticate_header(response.headers());
                    let body = read_error_body(response).await;

                    // The spec's session-expired signal is the 404 itself, so
                    // it triggers recovery whatever the body holds: nothing, a
                    // -32005, or another code such as the -32001 other SDKs
                    // use. Hand the message loop the -32005 frame it already
                    // recovers on, and leave the transport open for the
                    // re-initialize.
                    if status == reqwest::StatusCode::NOT_FOUND
                        && session_expiry_on_404
                        && let Some(id) = &reply_id
                    {
                        tracing::info!("HTTP 404 on a session request, signalling session expiry");
                        let _ = tx
                            .send(TransportEvent::Message(session_expired_frame(id)))
                            .await;
                        return;
                    }

                    // Forward a JSON-RPC error body so the message loop can
                    // detect -32005 (SessionNotFound) and trigger session
                    // recovery. If the server did not echo our request id (a
                    // null, absent, or foreign id such as a gateway's
                    // "server-error", on anything but the session-level
                    // -32005 signal), inject it so the awaiting caller is
                    // woken by this error instead of hanging. A response has
                    // no `reply_id`: its error body is forwarded only for the
                    // session signal, since any id it carries is the server's
                    // and could match one of the client's own pending
                    // requests.
                    // Only a complete body is decoded: a truncated prefix or
                    // a failed read stays a status-only error (#1647).
                    if let Some(mut v) = body.jsonrpc_error() {
                        let is_session_signal =
                            v.pointer("/error/code").and_then(|c| c.as_i64()) == Some(-32005);
                        if reply_id.is_none() && !is_session_signal {
                            tracing::warn!(status = %status, "reply POST returned a JSON-RPC error body");
                            return;
                        }
                        if !is_session_signal
                            && let Some(id) = &reply_id
                            && !v
                                .get("id")
                                .is_some_and(|actual| json_request_ids_match(actual, id))
                        {
                            v["id"] = id.clone();
                        }
                        if !is_session_signal && status_annotates_jsonrpc_error(status) {
                            merge_status_into_error(
                                &mut v,
                                status_error_data(status, &retry_after, &www_authenticate),
                            );
                        }
                        // A gateway's 502 or 504 can follow a forwarded
                        // request, so even with a JSON-RPC body the request
                        // may have run. Keep the error, record the outcome
                        // as open (#1730).
                        if !is_session_signal
                            && matches!(status.as_u16(), 502 | 504)
                            && let Some(id) = &reply_id
                            && let Ok(error) =
                                serde_json::from_value::<JsonRpcError>(v["error"].clone())
                        {
                            let failure = RequestFailure::new(id.clone(), error, Delivery::Unknown)
                                .with_http_status(status.as_u16());
                            let _ = tx.send(TransportEvent::RequestFailed(failure)).await;
                            return;
                        }
                        let _ = tx.send(TransportEvent::Message(v.to_string())).await;
                        return;
                    }

                    tracing::error!(status = %status, "HTTP error from server");
                    if let Some(id) = &reply_id {
                        let _ = tx
                            .send(status_failure(
                                id,
                                &status_error,
                                status_error_data(status, &retry_after, &www_authenticate),
                                status,
                            ))
                            .await;
                    }
                    // Only a status that says the endpoint is gone ends the
                    // transport. Anything else (a 429 from a rate limiter, a
                    // 502 or 503 from a gateway) failed this request alone
                    // and the next one may well succeed (#1553).
                    //
                    // A body that failed to read cannot say which it was: a
                    // complete JSON-RPC error on the same 404 (a sessionless
                    // server's method-not-found) would have left the
                    // transport open. Keep it open; if the endpoint really
                    // is gone, the next request's 404 closes it (#1715).
                    if status_ends_transport(status) && body != ErrorBody::ReadFailed {
                        connected.store(false, Ordering::Release);
                    }
                    return;
                }

                // Check if response is SSE-formatted
                if response_is_sse(&response) {
                    pump_post_sse(
                        response,
                        PostSseContext {
                            tx,
                            reply_id,
                            is_subscription,
                            is_modern_request,
                            last_event_id,
                            sse_retry_delay,
                            sse_reconnect_signal,
                            sse_listener_alive,
                            max_sse_event_size,
                        },
                    )
                    .await;
                } else {
                    // Non-SSE response: read body (bounded) and queue for recv().
                    match read_bounded_body(response, max_response_body_size).await {
                        Ok(body) if !body.is_empty() => {
                            let msgs = extract_json_messages(&body);
                            if msgs.is_empty() {
                                // A non-empty body that yields no JSON-RPC
                                // frames leaves the request uncorrelated. A
                                // response has no client request to wake;
                                // log instead.
                                if let Some(id) = &reply_id {
                                    let _ = tx
                                        .send(failed_request(
                                            id,
                                            "server returned an unparseable response body",
                                        ))
                                        .await;
                                } else {
                                    tracing::warn!(
                                        "reply POST returned an unparseable response body"
                                    );
                                }
                            } else {
                                // A `{}` or non-JSON body still yields one
                                // "frame", which the message loop drops.
                                let answered = reply_id
                                    .as_ref()
                                    .is_none_or(|id| frames_answer_request(&msgs, id));
                                for msg in msgs {
                                    let _ = tx.send(TransportEvent::Message(msg)).await;
                                }
                                if !answered && let Some(id) = &reply_id {
                                    let _ = tx.send(failed_request(id, NO_RESPONSE_IN_BODY)).await;
                                }
                            }
                        }
                        Ok(_) => {
                            // 2xx with an empty body: no frame to correlate the
                            // request, so wake the caller rather than hang. A
                            // response has no client request to wake; log
                            // instead.
                            if let Some(id) = &reply_id {
                                let _ = tx
                                    .send(failed_request(
                                        id,
                                        "server returned an empty response body",
                                    ))
                                    .await;
                            } else {
                                tracing::warn!("reply POST returned an empty response body");
                            }
                        }
                        Err(BoundedBodyError::TooLarge(message)) => {
                            // The connection itself is fine, only this
                            // reply was oversized: don't mark it
                            // disconnected. A response has no client
                            // request to wake; log instead.
                            tracing::error!(
                                error = %message,
                                "Background HTTP response body exceeded the size limit"
                            );
                            if let Some(id) = &reply_id {
                                let _ = tx.send(failed_request(id, &message)).await;
                            }
                        }
                        Err(BoundedBodyError::Io(e)) => {
                            // As with a failed send above: the body of this
                            // one response broke off, so this request fails
                            // alone and the transport stays connected (#1713).
                            let message = request_error_message(&e);
                            tracing::error!(error = %message, "Failed to read response body");
                            if let Some(id) = &reply_id {
                                let _ = tx
                                    .send(failed_request(
                                        id,
                                        &format!("failed to read response body: {message}"),
                                    ))
                                    .await;
                            }
                        }
                    }
                }
            });
            if let Some(request_id) = request_id {
                self.request_tasks.insert(request_id, task);
            }
            return Ok(());
        }

        // Handle initialize and notifications synchronously. Initialize
        // extracts session headers, and notifications expect a bare 202.
        let response = send_http_request(
            request,
            &self.url,
            &operation,
            #[cfg(feature = "oauth-client")]
            self.token_provider.clone(),
            #[cfg(feature = "oauth-client")]
            self.scope_escalation.clone(),
            #[cfg(feature = "oauth-client")]
            initial_scope_revision,
        )
        .await
        .map_err(|e| Error::Transport(e.message))?;

        let status = response.status();

        // Extract session headers before consuming the body
        let new_session_id = response
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        let new_protocol_version = response
            .headers()
            .get("mcp-protocol-version")
            .filter(|_| !self.initialize_version_negotiated)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());

        // 202 Accepted = notification acknowledged, no body
        if status == reqwest::StatusCode::ACCEPTED {
            // Still update session state if headers present
            if !is_modern_request && let Some(sid) = new_session_id {
                self.session_id = Some(sid);
            }
            if let Some(pv) = new_protocol_version {
                self.protocol_version.send_replace(Some(pv));
            }
            // A request is owed a response; a 202 leaves its caller waiting.
            if let Some(id) = &reply_id {
                self.queue_incoming(failed_request(id, ACCEPTED_WITHOUT_RESPONSE))
                    .await?;
            }
            return Ok(());
        }

        if !status.is_success() {
            let mut status_error = http_status_error(status, response.headers());
            let body = read_error_body(response).await;
            if is_modern_request && let Some(mut error) = body.jsonrpc_error() {
                if let Some(id) = parsed_message.as_ref().and_then(|value| value.get("id"))
                    && !error
                        .get("id")
                        .is_some_and(|actual| json_request_ids_match(actual, id))
                {
                    error["id"] = id.clone();
                }
                self.queue_incoming(TransportEvent::Message(error.to_string()))
                    .await?;
                return Ok(());
            }
            // 404 only signals an expired session once a session exists.
            // Before that (the initial `initialize`), a 404 means the URL is
            // wrong, and reporting it as "Session expired" sends users
            // hunting session bugs instead of checking the endpoint path.
            if status == reqwest::StatusCode::NOT_FOUND
                && self.config.session_recovery
                && self.session_id.is_some()
            {
                return Err(Error::SessionExpired);
            }
            if status == reqwest::StatusCode::NOT_FOUND && self.session_id.is_none() {
                status_error = "HTTP 404: MCP endpoint not found (check the endpoint path; \
                     some servers serve MCP at the root, others at /mcp)"
                    .to_string();
            }
            if reply_id.is_some() {
                return Err(Error::JsonRpc(
                    JsonRpcError::connection_closed(status_error)
                        .with_delivery(status_delivery(status), Some(status.as_u16())),
                ));
            }
            return Err(Error::Transport(status_error));
        }

        // Update session state
        if let Some(pv) = new_protocol_version {
            self.protocol_version.send_replace(Some(pv));
        }
        let start_listener = if !is_modern_request && let Some(sid) = new_session_id {
            let start_listener = self.session_id.is_none() && self.config.auto_sse;
            self.session_id = Some(sid);
            start_listener
        } else {
            false
        };

        let streamed_response = response_is_sse(&response);
        let buffered_initialize = method == Some("initialize") && !streamed_response;
        // A streamed initialize can depend on the listener opening its GET.
        if start_listener && !buffered_initialize {
            self.start_sse_stream();
        }

        // A request answered with an SSE stream is read on its own task, as on
        // the session path, instead of to EOF here. The server may send a
        // request on that stream (`initialize` answered by a ping, say) and
        // hold the final reply until it is answered, and the message loop
        // that answers it is the caller of this method (#1558).
        if streamed_response && reply_id.is_some() {
            let request_id = reply_id
                .clone()
                .and_then(|value| serde_json::from_value(value).ok());
            self.request_tasks.retain(|_, task| !task.is_finished());
            let task = tokio::spawn(pump_post_sse(
                response,
                PostSseContext {
                    tx: self.incoming_tx.clone(),
                    reply_id,
                    is_subscription: false,
                    is_modern_request,
                    last_event_id: self.last_event_id.clone(),
                    sse_retry_delay: self.sse_retry_delay.clone(),
                    sse_reconnect_signal: self.sse_reconnect_signal.clone(),
                    sse_listener_alive: self.sse_listener_alive.clone(),
                    max_sse_event_size: self.config.max_sse_event_size,
                },
            ));
            if let Some(request_id) = request_id {
                self.request_tasks.insert(request_id, task);
            }
            return Ok(());
        }

        // Read response body (bounded) and queue for recv()
        let body = match read_bounded_body(response, self.config.max_response_body_size).await {
            Ok(body) => body,
            Err(BoundedBodyError::TooLarge(message)) => {
                // The connection itself is fine, only this reply was
                // oversized: queue the error like #1465's fix does instead
                // of failing the transport, so the caller sees a transport
                // error rather than hanging.
                if let Some(id) = &reply_id {
                    self.queue_incoming(failed_request(id, &message)).await?;
                }
                return Ok(());
            }
            Err(BoundedBodyError::Io(e)) => {
                return Err(Error::Transport(format!(
                    "Failed to read response: {}",
                    request_error_message(&e)
                )));
            }
        };

        let msgs = extract_json_messages(&body);
        if buffered_initialize {
            for msg in &msgs {
                if let Ok(parsed) = serde_json::from_str(msg)
                    && self.capture_initialize_reply(&parsed)
                {
                    break;
                }
            }
            if start_listener {
                self.start_sse_stream();
            }
        }
        let answered = reply_id
            .as_ref()
            .is_none_or(|id| frames_answer_request(&msgs, id));
        let no_reply = if msgs.is_empty() {
            "server returned an empty response body"
        } else {
            NO_RESPONSE_IN_BODY
        };
        for msg in msgs {
            self.queue_incoming(TransportEvent::Message(msg)).await?;
        }
        // Wake the caller rather than leave it parked on a reply that is not
        // coming. The transport itself is still healthy.
        if !answered && let Some(id) = &reply_id {
            self.queue_incoming(failed_request(id, no_reply)).await?;
        }

        Ok(())
    }

    async fn recv(&mut self) -> Result<Option<String>> {
        Ok(self.recv_event().await?.map(|event| match event {
            TransportEvent::Message(message) => message,
            TransportEvent::RequestFailed(failure) => failure.to_frame(),
        }))
    }

    async fn recv_event(&mut self) -> Result<Option<TransportEvent>> {
        let message = loop {
            if let Some(failure) = &mut self.pending_listener_failure {
                if failure.queued > 0 {
                    // Once the listener ends, newer POST arrivals cannot
                    // delay reporting its error indefinitely.
                    let message = self.incoming_rx.recv().await;
                    failure.queued -= 1;
                    break message;
                }
                let failure = self.pending_listener_failure.take().unwrap().failure;
                if failure.disconnect {
                    self.connected.store(false, Ordering::Release);
                }
                return Err(failure.error);
            }
            if let Some(listener) = &mut self.sse_task {
                tokio::select! {
                    biased;
                    outcome = listener => {
                        self.sse_task = None;
                        if let Ok(Err(failure)) = outcome {
                            // A queued POST can start recovery before this
                            // failure is delivered. Its replacement listener
                            // still needs the initial-GET retry guard.
                            self.replacing_expired_listener =
                                matches!(failure.error, Error::SessionExpired);
                            self.pending_listener_failure = Some(PendingListenerFailure {
                                failure,
                                queued: self.incoming_rx.len(),
                            });
                        }
                    }
                    msg = self.incoming_rx.recv() => break msg,
                }
            } else {
                break self.incoming_rx.recv().await;
            }
        };
        match message {
            // Capture streamed initialize replies and normalize tools/list
            // on the transport-owning task before delivering the frame.
            Some(TransportEvent::Message(msg)) => Ok(Some(TransportEvent::Message(
                self.normalize_incoming_message(msg),
            ))),
            Some(TransportEvent::RequestFailed(failure)) => {
                // A failed initialize still ends the wait for its reply.
                if let Ok(frame) = serde_json::from_str(&failure.to_frame()) {
                    self.capture_initialize_reply(&frame);
                }
                Ok(Some(TransportEvent::RequestFailed(failure)))
            }
            None => {
                self.connected.store(false, Ordering::Release);
                Ok(None)
            }
        }
    }

    fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }

    fn has_pending_session_failure(&self) -> bool {
        // The flag covers a listener that has failed but whose outcome
        // `recv_event` has not polled yet. A command handled in that window
        // could reset the session and discard the backlog.
        self.pending_listener_failure.is_some()
            || (self.sse_task.is_some() && self.listener_failed.load(Ordering::Acquire))
    }

    async fn close(&mut self) -> Result<()> {
        self.connected.store(false, Ordering::Release);
        self.pending_listener_failure = None;

        for (_, task) in self.request_tasks.drain() {
            task.abort();
        }

        // Abort SSE task
        if let Some(task) = self.sse_task.take() {
            task.abort();
        }

        // Send DELETE to terminate the session (best effort). Clearing
        // `session_id` up front, regardless of outcome, is what makes `Drop`
        // a no-op if it runs afterward.
        if let Some(session_id) = self.session_id.take() {
            let protocol_version = self.protocol_version.borrow().clone();
            send_session_delete(SessionDeleteParams {
                client: self.client.clone(),
                url: self.url.clone(),
                session_id,
                protocol_version,
                headers: self.config.headers.clone(),
                #[cfg(feature = "oauth-client")]
                token_provider: self.token_provider.clone(),
            })
            .await;
        }

        Ok(())
    }

    async fn reset_session(&mut self) {
        tracing::info!("Resetting session for re-initialization");

        for (_, task) in self.request_tasks.drain() {
            task.abort();
        }

        // A POST can trigger reset after the GET listener has already
        // returned but before recv_event has observed its outcome.
        if let Some(task) = self.sse_task.take() {
            task.abort();
            if let Ok(Err(failure)) = task.await {
                self.replacing_expired_listener = matches!(failure.error, Error::SessionExpired);
                if failure.disconnect {
                    self.connected.store(false, Ordering::Release);
                }
            }
        }

        // Clear session state but keep the transport alive
        if self
            .pending_listener_failure
            .take()
            .is_some_and(|pending| pending.failure.disconnect)
        {
            self.connected.store(false, Ordering::Release);
        }
        self.session_id = None;
        self.protocol_version = watch::Sender::new(None);
        self.initialize_request_id = None;
        self.initialize_reply_seen = false;
        self.initialize_version_negotiated = false;
        // Isolate the new session even from a send that raced task abortion.
        // Replies to server-initiated requests have no client request task:
        // a late failure of one must not mark the replacement disconnected.
        self.connected = Arc::new(AtomicBool::new(self.is_connected()));
        self.last_event_id = Arc::new(RwLock::new(None));
        self.sse_retry_delay = Arc::new(RwLock::new(None));
        self.sse_reconnect_signal = Arc::new(Notify::new());
        (self.incoming_tx, self.incoming_rx) = mpsc::channel(self.config.channel_capacity);
    }

    async fn end_session(&mut self) {
        if let Some(session_id) = self.session_id.clone() {
            let protocol_version = self.protocol_version.borrow().clone();
            send_session_delete(SessionDeleteParams {
                client: self.client.clone(),
                url: self.url.clone(),
                session_id,
                protocol_version,
                headers: self.config.headers.clone(),
                #[cfg(feature = "oauth-client")]
                token_provider: self.token_provider.clone(),
            })
            .await;
        }
        self.reset_session().await;
    }

    fn supports_session_recovery(&self) -> bool {
        self.config.session_recovery
    }

    async fn cancel_request(&mut self, request_id: &RequestId) -> Result<()> {
        let mut in_flight = false;
        if let Some(task) = self.request_tasks.remove(request_id) {
            // Dropping reqwest's response byte stream closes this request's
            // HTTP response body, which is the final protocol's cancellation
            // signal. Other concurrent POST streams remain alive.
            in_flight = !task.is_finished();
            task.abort();
            let _ = task.await;
        }

        // On a 2025-11-25 session a closed connection is not a cancellation,
        // so the server keeps working unless it is told. The session id is
        // only held on that path; the final protocol is sessionless. The
        // spec forbids cancelling `initialize`.
        if in_flight
            && self.session_id.is_some()
            && self.initialize_request_id.as_ref() != Some(request_id)
        {
            let notification = serde_json::json!({
                "jsonrpc": "2.0",
                "method": "notifications/cancelled",
                "params": { "requestId": request_id },
            });
            // The POST is already aborted, so a failed notification leaves
            // nothing to retry; report success so the request is not kept
            // pending for a response that can no longer arrive.
            if let Err(error) = self.send(&notification.to_string()).await {
                tracing::warn!(%error, "Failed to send notifications/cancelled");
            }
        }
        Ok(())
    }
}

/// Best-effort teardown when a transport is dropped without an explicit
/// `close()`.
///
/// Aborts every in-flight task the transport owns. `close()` already drains
/// `request_tasks` and takes `sse_task`, so if `close()` ran first this is a
/// no-op; the fields are already empty. Also sends the session-termination
/// `DELETE`, spawned rather than awaited since `Drop::drop` cannot be async,
/// and only when a Tokio runtime is reachable from the current thread.
impl Drop for HttpClientTransport {
    fn drop(&mut self) {
        for (_, task) in self.request_tasks.drain() {
            task.abort();
        }
        if let Some(task) = self.sse_task.take() {
            task.abort();
        }

        // `session_id` is only `Some` for an established legacy (2025-11-25)
        // session; the 2026-07-28 stateless path never sets it (see
        // `is_modern_request` above), and `close()` clears it once its own
        // DELETE has been sent, which keeps this idempotent with `close()`.
        let Some(session_id) = self.session_id.take() else {
            return;
        };
        // Dropping outside a runtime (e.g. a transport built but never
        // connected) must not panic; there is nowhere to spawn the request.
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };

        let params = SessionDeleteParams {
            client: self.client.clone(),
            url: self.url.clone(),
            session_id,
            protocol_version: self.protocol_version.borrow().clone(),
            headers: self.config.headers.clone(),
            #[cfg(feature = "oauth-client")]
            token_provider: self.token_provider.clone(),
        };
        handle.spawn(send_session_delete(params));
    }
}

// =============================================================================
// POST Response Streams
// =============================================================================

/// What [`pump_post_sse`] needs from the transport that spawned it.
struct PostSseContext {
    tx: mpsc::Sender<TransportEvent>,
    /// The id of the request this stream answers, or `None` for a reply to a
    /// server request, which is owed nothing.
    reply_id: Option<serde_json::Value>,
    is_subscription: bool,
    is_modern_request: bool,
    last_event_id: Arc<RwLock<Option<String>>>,
    sse_retry_delay: Arc<RwLock<Option<Duration>>>,
    sse_reconnect_signal: Arc<Notify>,
    sse_listener_alive: Arc<AtomicBool>,
    max_sse_event_size: usize,
}

/// Marks the GET listener as running for as long as it lives, so a POST
/// stream that hands resumption to the listener can tell whether anything
/// will resume it. Dropped when the listener task ends or is aborted.
struct ListenerAliveGuard(Arc<AtomicBool>);

impl ListenerAliveGuard {
    fn new(alive: Arc<AtomicBool>) -> Self {
        alive.store(true, Ordering::Release);
        Self(alive)
    }
}

impl Drop for ListenerAliveGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Forward the events of a POST's SSE response to the message loop as they
/// arrive, until the request's final reply or the end of the stream.
///
/// Every frame is queued as soon as its event is complete, so the client can
/// answer a server request sent on this stream (ping, sampling, elicitation)
/// before the final reply, which the server may be holding until it has.
/// A stream that ends without that reply wakes the caller with an error.
async fn pump_post_sse(response: reqwest::Response, ctx: PostSseContext) {
    let PostSseContext {
        tx,
        reply_id,
        is_subscription,
        is_modern_request,
        last_event_id,
        sse_retry_delay,
        sse_reconnect_signal,
        sse_listener_alive,
        max_sse_event_size,
    } = ctx;

    // Stream SSE response to extract id/retry fields
    let mut stream = response.bytes_stream();
    let mut parser = SseParser::with_limit(max_sse_event_size);
    let mut had_retry = false;
    let mut had_data = false;
    let mut subscription_acknowledged = false;

    use futures::StreamExt;
    while let Some(result) = stream.next().await {
        match result {
            Ok(bytes) => {
                let events = match parser.feed(&bytes) {
                    Ok(events) => events,
                    Err(e) => {
                        // A single event exceeded the cap: stop reading
                        // this stream instead of buffering without bound.
                        // Only this response is lost. The transport and
                        // every other request are unaffected, so fail
                        // this request alone and stay connected (#1715).
                        // A response has no client request to wake; log
                        // instead.
                        tracing::error!(error = %e, "POST SSE stream terminated");
                        if let Some(id) = &reply_id {
                            let _ = tx.send(failed_request(id, &e.to_string())).await;
                        }
                        return;
                    }
                };
                for event in events {
                    // The change covers this event's own block and any
                    // ID-only blocks since the previous event, so the
                    // cursor moves in stream order (#1806).
                    apply_cursor_change(&last_event_id, event.cursor).await;
                    if let Some(retry_ms) = event.retry {
                        *sse_retry_delay.write().await = Some(Duration::from_millis(retry_ms));
                        had_retry = true;
                    }
                    if !event.data.is_empty() {
                        had_data = true;
                        let value = serde_json::from_str::<serde_json::Value>(&event.data);
                        let value = match value {
                            Ok(value) => value,
                            Err(error) if is_subscription => {
                                if let Some(id) = &reply_id {
                                    let _ = tx
                                        .send(failed_request(
                                            id,
                                            &format!(
                                                "subscription stream returned invalid JSON: {error}"
                                            ),
                                        ))
                                        .await;
                                }
                                return;
                            }
                            Err(_) => {
                                let _ = tx.send(TransportEvent::Message(event.data)).await;
                                continue;
                            }
                        };
                        let is_terminal = value.get("id").zip(reply_id.as_ref()).is_some_and(
                            |(actual, expected)| json_request_ids_match(actual, expected),
                        ) && (value.get("result").is_some()
                            || value.get("error").is_some());

                        if is_subscription {
                            let violation = if is_terminal {
                                if value.get("error").is_some() {
                                    None
                                } else if !subscription_acknowledged {
                                    Some("subscriptions/listen completed before acknowledgment")
                                } else if !value
                                    .pointer(
                                        "/result/_meta/io.modelcontextprotocol~1subscriptionId",
                                    )
                                    .zip(reply_id.as_ref())
                                    .is_some_and(|(actual, expected)| {
                                        json_request_ids_match(actual, expected)
                                    })
                                {
                                    Some(
                                        "subscriptions/listen result carried a missing or mismatched subscription ID",
                                    )
                                } else {
                                    None
                                }
                            } else if value.get("method").is_some() && value.get("id").is_none() {
                                let correlated = value
                                    .pointer(
                                        "/params/_meta/io.modelcontextprotocol~1subscriptionId",
                                    )
                                    .zip(reply_id.as_ref())
                                    .is_some_and(|(actual, expected)| {
                                        json_request_ids_match(actual, expected)
                                    });
                                let is_acknowledgment =
                                    value.get("method").and_then(serde_json::Value::as_str)
                                        == Some(notifications::SUBSCRIPTIONS_ACKNOWLEDGED);
                                if !correlated {
                                    Some(
                                        "subscription notification carried a missing or mismatched subscription ID",
                                    )
                                } else if !subscription_acknowledged && !is_acknowledgment {
                                    Some("subscription notification arrived before acknowledgment")
                                } else if subscription_acknowledged && is_acknowledgment {
                                    Some("subscription stream sent a duplicate acknowledgment")
                                } else {
                                    if is_acknowledgment {
                                        subscription_acknowledged = true;
                                    }
                                    None
                                }
                            } else {
                                Some("subscription stream returned an unrelated JSON-RPC message")
                            };
                            if let Some(message) = violation {
                                if let Some(id) = &reply_id {
                                    let _ = tx.send(failed_request(id, message)).await;
                                }
                                return;
                            }
                        }
                        let _ = tx.send(TransportEvent::Message(event.data)).await;
                        if is_terminal {
                            // The request is complete. Close the response
                            // body ourselves even if a non-conforming server
                            // leaves the SSE stream open after its final reply.
                            // Blocks after the reply are not read, so their
                            // cursor changes are not applied either, whether
                            // they arrived in this chunk or would in a later
                            // one.
                            return;
                        }
                    }
                }
                // ID-only blocks after the last event of this chunk.
                apply_cursor_change(&last_event_id, parser.take_cursor_change()).await;
            }
            Err(e) => {
                tracing::warn!(error = %request_error_message(&e), "POST SSE stream error");
                break;
            }
        }
    }

    // If the POST SSE stream closed with a retry hint but no data, the
    // server expects us to resume over the GET stream. Signal the SSE loop
    // to close its current stream and reconnect with the updated
    // last_event_id and sse_retry_delay. That only helps while a listener
    // is running: with `auto_sse: false`, or after the listener has given
    // up, nothing resumes the stream, so fail the request instead of
    // leaving its caller waiting (#1715).
    let hands_off_to_listener = !is_modern_request && had_retry && !had_data;
    if hands_off_to_listener && sse_listener_alive.load(Ordering::Acquire) {
        sse_reconnect_signal.notify_one();
    } else if hands_off_to_listener {
        if let Some(id) = &reply_id {
            let _ = tx.send(failed_request(id, NO_LISTENER_TO_RESUME)).await;
        } else {
            tracing::warn!(
                reason = NO_LISTENER_TO_RESUME,
                "reply POST stream closed unexpectedly"
            );
        }
    } else {
        // The response stream closed without ever delivering a
        // terminal response. Acknowledgments and ordinary
        // notifications do not complete a request, so wake the
        // caller rather than leave it hanging. A response has
        // no client request to wake; log instead.
        let reason = if had_data {
            "server closed the response stream before the final reply"
        } else {
            "server closed the response stream without a reply"
        };
        if let Some(id) = &reply_id {
            let _ = tx.send(failed_request(id, reason)).await;
        } else {
            tracing::warn!(reason, "reply POST stream closed unexpectedly");
        }
    }
}

// =============================================================================
// Session Termination
// =============================================================================

/// Owned inputs for the best-effort session-termination `DELETE`, shared by
/// `close()` (awaited inline) and `Drop` (spawned, since `drop()` cannot
/// await).
struct SessionDeleteParams {
    client: reqwest::Client,
    url: String,
    session_id: String,
    protocol_version: Option<String>,
    headers: HashMap<String, String>,
    #[cfg(feature = "oauth-client")]
    token_provider: Option<Arc<dyn TokenProvider>>,
}

/// Send the session-termination `DELETE`, best effort: errors and non-2xx
/// responses are ignored since the server will otherwise reclaim the session
/// on its own idle timeout.
async fn send_session_delete(params: SessionDeleteParams) {
    let SessionDeleteParams {
        client,
        url,
        session_id,
        protocol_version,
        headers,
        #[cfg(feature = "oauth-client")]
        token_provider,
    } = params;

    let mut request = client
        .delete(&url)
        .header("mcp-session-id", &session_id)
        .timeout(SESSION_DELETE_TIMEOUT);

    if let Some(version) = protocol_version {
        request = request.header("mcp-protocol-version", version);
    }

    for (key, value) in &headers {
        request = request.header(key.as_str(), value.as_str());
    }

    // Dynamic token provider overrides the static Authorization header.
    #[cfg(feature = "oauth-client")]
    if let Some(ref provider) = token_provider
        && let Ok(token) = provider.get_token().await
        && let Ok(auth_headers) = bearer_headers(&token)
    {
        request = request.headers(auth_headers);
    }

    let _ = request.send().await;
}

// =============================================================================
// SSE Stream Background Loop
// =============================================================================

/// Parameters for the SSE background loop.
struct SseLoopParams {
    url: String,
    client: reqwest::Client,
    session_id: String,
    replacement: bool,
    protocol_version: watch::Receiver<Option<String>>,
    tx: mpsc::Sender<TransportEvent>,
    last_event_id: Arc<RwLock<Option<String>>>,
    sse_retry_delay: Arc<RwLock<Option<Duration>>>,
    reconnect_signal: Arc<Notify>,
    connected: Arc<AtomicBool>,
    config: HttpClientConfig,
    #[cfg(feature = "oauth-client")]
    token_provider: Option<Arc<dyn TokenProvider>>,
}

/// Background loop that maintains the SSE stream connection.
///
/// Opens a GET request with `Accept: text/event-stream` and parses
/// incoming SSE events. Events are pushed into the mpsc channel for
/// `recv()` to return. Supports reconnection with `Last-Event-ID`.
async fn sse_stream_loop(params: SseLoopParams) -> std::result::Result<(), ListenerFailure> {
    let SseLoopParams {
        url,
        client,
        session_id,
        mut replacement,
        protocol_version,
        tx,
        last_event_id,
        sse_retry_delay,
        reconnect_signal,
        connected,
        config,
        #[cfg(feature = "oauth-client")]
        token_provider,
    } = params;
    let mut reconnect_attempts = 0u32;

    loop {
        if !connected.load(Ordering::Acquire) {
            break;
        }

        let mut request = client
            .get(&url)
            .header("Accept", "text/event-stream")
            .header("mcp-session-id", &session_id);

        // Reconnects can use a version learned after the initial GET.
        if let Some(ref version) = *protocol_version.borrow() {
            request = request.header("mcp-protocol-version", version);
        }

        for (key, value) in &config.headers {
            request = request.header(key.as_str(), value.as_str());
        }

        // Dynamic token provider overrides static Authorization header
        #[cfg(feature = "oauth-client")]
        if let Some(ref provider) = token_provider {
            match provider.get_token().await {
                Ok(token) => match bearer_headers(&token) {
                    Ok(headers) => request = request.headers(headers),
                    Err(error) => {
                        tracing::warn!(%error, "Token provider failed for SSE connection");
                        break;
                    }
                },
                Err(_) => {
                    tracing::warn!("Token provider failed for SSE connection");
                    break;
                }
            }
        }

        // Send Last-Event-ID for stream resumption
        if let Some(ref lei) = *last_event_id.read().await {
            request = request.header("Last-Event-ID", lei.clone());
        }

        let response = match request.send().await {
            Ok(r) if r.status().is_success() => {
                replacement = false;
                reconnect_attempts = 0;
                r
            }
            Ok(r) if r.status() == reqwest::StatusCode::NOT_FOUND => {
                // A replacement session that immediately rejects its own GET
                // must not turn a missing endpoint into an initialize loop.
                if replacement {
                    tracing::warn!("Replacement session expired on its initial listener GET");
                }
                return Err(ListenerFailure {
                    error: Error::SessionExpired,
                    disconnect: replacement,
                });
            }
            Ok(r) => {
                tracing::warn!(status = %r.status(), "SSE connection rejected");
                break;
            }
            Err(e) => {
                tracing::warn!(error = %request_error_message(&e), "SSE connection failed");
                if !config.sse_reconnect || reconnect_attempts >= config.max_sse_reconnect_attempts
                {
                    break;
                }
                reconnect_attempts += 1;
                let delay = sse_retry_delay
                    .read()
                    .await
                    .unwrap_or(config.sse_reconnect_delay);
                tokio::time::sleep(delay).await;
                continue;
            }
        };

        // Parse SSE stream, also listening for reconnect signals from POST handlers
        let mut stream = response.bytes_stream();
        let mut parser = SseParser::with_limit(config.max_sse_event_size);

        use futures::StreamExt;
        loop {
            tokio::select! {
                chunk = stream.next() => {
                    match chunk {
                        Some(Ok(bytes)) => {
                            let events = match parser.feed(&bytes) {
                                Ok(events) => events,
                                Err(e) => {
                                    // A single event exceeded the cap;
                                    // terminate the stream (no reconnect,
                                    // the server would just repeat it)
                                    // instead of buffering without bound.
                                    tracing::error!(error = %e, "SSE stream terminated");
                                    connected.store(false, Ordering::Release);
                                    return Ok(());
                                }
                            };
                            for event in events {
                                apply_cursor_change(&last_event_id, event.cursor).await;
                                if let Some(retry_ms) = event.retry {
                                    *sse_retry_delay.write().await = Some(Duration::from_millis(retry_ms));
                                }
                                if !event.data.is_empty() && tx.send(TransportEvent::Message(event.data)).await.is_err() {
                                    return Ok(()); // Channel closed, transport dropped
                                }
                            }
                            // ID-only blocks after the last event of this chunk.
                            apply_cursor_change(&last_event_id, parser.take_cursor_change()).await;
                        }
                        Some(Err(e)) => {
                            tracing::warn!(error = %request_error_message(&e), "SSE stream error");
                            break;
                        }
                        None => {
                            tracing::debug!("SSE stream ended");
                            break;
                        }
                    }
                }
                _ = reconnect_signal.notified() => {
                    tracing::debug!("SSE reconnect signal received, closing current stream");
                    break;
                }
            }
        }

        // Attempt reconnection
        if !config.sse_reconnect
            || !connected.load(Ordering::Acquire)
            || reconnect_attempts >= config.max_sse_reconnect_attempts
        {
            break;
        }
        reconnect_attempts += 1;
        let delay = sse_retry_delay
            .read()
            .await
            .unwrap_or(config.sse_reconnect_delay);
        tracing::info!(
            attempt = reconnect_attempts,
            max = config.max_sse_reconnect_attempts,
            delay_ms = delay.as_millis() as u64,
            "Reconnecting SSE stream"
        );
        tokio::time::sleep(delay).await;
    }
    Ok(())
}

// =============================================================================
// SSE Parser
// =============================================================================

/// Extract JSON messages from a response body.
///
/// If the body is SSE-formatted (`event: message\ndata: ...\n\n`), extracts the
/// `data:` content from each event. Otherwise returns the body as-is.
/// A request this transport failed itself, with an open outcome.
///
/// A post-session request POST is spawned in the background (so the message
/// loop can keep servicing the SSE stream), which means its failures happen
/// out of band from the caller. The caller is parked on the request id in the
/// message loop's correlation map; if the background POST fails before a real
/// response reaches the incoming channel, we must still deliver a failure for
/// this id or the caller hangs until the process exits. It reaches the caller
/// as a `-32000` error naming the transport-level cause, with its delivery
/// state recorded from this typed event rather than a frame a server could
/// also send (#1730).
fn failed_request(id: &serde_json::Value, message: &str) -> TransportEvent {
    failed_request_with(id, message, Delivery::Unknown)
}

/// [`failed_request`] with an explicit delivery state.
fn failed_request_with(
    id: &serde_json::Value,
    message: &str,
    delivery: Delivery,
) -> TransportEvent {
    TransportEvent::RequestFailed(RequestFailure::new(
        id.clone(),
        JsonRpcError {
            code: -32000,
            message: message.to_string(),
            data: None,
        },
        delivery,
    ))
}

/// A request that failed with a status-only HTTP error, its status details in
/// `data`.
fn status_failure(
    id: &serde_json::Value,
    message: &str,
    data: serde_json::Value,
    status: reqwest::StatusCode,
) -> TransportEvent {
    TransportEvent::RequestFailed(
        RequestFailure::new(
            id.clone(),
            JsonRpcError {
                code: -32000,
                message: message.to_string(),
                data: Some(data),
            },
            status_delivery(status),
        )
        .with_http_status(status.as_u16()),
    )
}

/// Whether a non-success status means the endpoint itself is gone, as opposed
/// to a transient failure of the one request it answered.
fn status_ends_transport(status: reqwest::StatusCode) -> bool {
    matches!(
        status,
        reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::GONE
    )
}

/// The raw `Retry-After` header value, if present and readable.
fn retry_after_header(headers: &reqwest::header::HeaderMap) -> Option<String> {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.trim().to_string())
}

/// The `WWW-Authenticate` challenge, if the response carries one. Several
/// header lines are joined with `, `, which RFC 9110 defines as equivalent.
fn www_authenticate_header(headers: &reqwest::header::HeaderMap) -> Option<String> {
    let values: Vec<&str> = headers
        .get_all(reqwest::header::WWW_AUTHENTICATE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .map(str::trim)
        .collect();
    (!values.is_empty()).then(|| values.join(", "))
}

/// The `data` attached to the error for a non-success HTTP status; read it
/// back with [`HttpStatusDetails::from_error`].
fn status_error_data(
    status: reqwest::StatusCode,
    retry_after: &Option<String>,
    www_authenticate: &Option<String>,
) -> serde_json::Value {
    let mut data = serde_json::json!({ "httpStatus": status.as_u16() });
    if let Some(raw) = retry_after {
        data["retryAfter"] = serde_json::Value::String(raw.clone());
    }
    if let Some(challenge) = www_authenticate {
        data["wwwAuthenticate"] = serde_json::Value::String(challenge.clone());
    }
    data
}

/// Whether the status of a response with a JSON-RPC error body is recorded in
/// that error's `data`.
///
/// Limited to the statuses a caller acts on apart from the JSON-RPC code: an
/// authorization failure (401, 403) and a rate limit (429). Other statuses
/// that carry a JSON-RPC body (400 with -32602, 404 with -32601) are ordinary
/// in-band errors whose `data` stays exactly what the server sent.
fn status_annotates_jsonrpc_error(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 401 | 403 | 429)
}

/// Record `status_data` (see [`status_error_data`]) in the `data` of the
/// JSON-RPC error in `frame`, keeping whatever the server put there.
///
/// - No `data`: it becomes `status_data`.
/// - An object: the status keys are added where absent, so a server that sent
///   its own `httpStatus` wins.
/// - Any other value (a string, an array): it moves under `serverData` next
///   to the status keys.
fn merge_status_into_error(frame: &mut serde_json::Value, status_data: serde_json::Value) {
    let Some(error) = frame
        .get_mut("error")
        .and_then(serde_json::Value::as_object_mut)
    else {
        return;
    };
    let data = error.entry("data").or_insert(serde_json::Value::Null);
    match data {
        serde_json::Value::Null => *data = status_data,
        serde_json::Value::Object(existing) => {
            if let serde_json::Value::Object(additions) = status_data {
                for (key, value) in additions {
                    existing.entry(key).or_insert(value);
                }
            }
        }
        other => {
            let original = other.take();
            let mut wrapped = status_data;
            wrapped["serverData"] = original;
            *other = wrapped;
        }
    }
}

/// The frame that tells the message loop the session behind request `id` is
/// gone: the `-32005` (SessionNotFound) error it recovers on.
fn session_expired_frame(id: &serde_json::Value) -> String {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": -32005, "message": "Session not found (HTTP 404)" },
    })
    .to_string()
}

/// The HTTP status of a non-success response, with its `Retry-After` and
/// `WWW-Authenticate` headers if the server sent them.
///
/// The failed request reaches the caller as an [`Error::JsonRpc`], and the
/// transport stays usable for the next request. The details ride in the
/// error's `data` as `{"httpStatus": 503, "retryAfter": "7"}`;
/// [`from_error`](Self::from_error) reads them back, for a retry policy that
/// needs to tell a transient failure from a dead server, or an authorization
/// failure from an ordinary error.
///
/// Two cases carry them:
///
/// - A status with no JSON-RPC error body (a 429 from a rate limiter, a 502
///   or 503 from a gateway). The error has code `-32000`.
/// - A 401, 403 or 429 whose body is a JSON-RPC error. That error is the
///   server's own, code and message included, with the status added to its
///   `data` (#1555): an existing object `data` keeps its keys and gains the
///   status keys where absent, and any other `data` moves under `serverData`.
///
/// A `404` or `410` with no JSON-RPC body still closes the transport, since
/// either means the endpoint is gone; a `404` on a session request instead
/// recovers the session. The status of a failed initial `initialize` request
/// is available through [`Error::http_status`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpStatusDetails {
    /// The HTTP status code of the response.
    pub status: u16,
    /// The raw `Retry-After` header value: delta-seconds (`"7"`) or an
    /// HTTP-date, passed through unparsed.
    pub retry_after: Option<String>,
    /// The raw `WWW-Authenticate` challenge, as sent with a 401 or a 403.
    /// Several header lines are joined with `, `.
    pub www_authenticate: Option<String>,
}

impl HttpStatusDetails {
    /// Read the details from an error, if it came from a non-success HTTP
    /// status.
    pub fn from_error(error: &Error) -> Option<Self> {
        let Error::JsonRpc(error) = error else {
            return None;
        };
        let data = error.data.as_ref()?;
        let status = u16::try_from(data.get("httpStatus")?.as_u64()?).ok()?;
        let retry_after = data
            .get("retryAfter")
            .and_then(|value| value.as_str())
            .map(str::to_string);
        let www_authenticate = data
            .get("wwwAuthenticate")
            .and_then(|value| value.as_str())
            .map(str::to_string);
        Some(Self {
            status,
            retry_after,
            www_authenticate,
        })
    }

    /// The `Retry-After` value as a delay, when it is delta-seconds. `None`
    /// when absent or an HTTP-date.
    pub fn retry_after_delay(&self) -> Option<Duration> {
        self.retry_after
            .as_deref()?
            .parse::<u64>()
            .ok()
            .map(Duration::from_secs)
    }
}

/// Error for a request whose 2025-11-25 POST stream ended after a `retry:`
/// event and no data, handing resumption to a GET listener that is not
/// running (`auto_sse: false`, or a listener that has stopped).
const NO_LISTENER_TO_RESUME: &str =
    "server closed the response stream for resumption, but no SSE listener is running to resume it";

/// Error for a request answered with `202 Accepted`, which acknowledges
/// notifications and replies but carries no response.
const ACCEPTED_WITHOUT_RESPONSE: &str =
    "server answered the request with 202 Accepted instead of a response";

/// Error for a response body that holds no reply to the request it answers.
const NO_RESPONSE_IN_BODY: &str = "server response did not contain a reply to this request";

/// Whether `frames` include the final response (a `result` or an `error`) to
/// the request with `id` (#1465).
fn frames_answer_request(frames: &[String], id: &serde_json::Value) -> bool {
    frames.iter().any(|frame| {
        serde_json::from_str::<serde_json::Value>(frame).is_ok_and(|value| {
            value
                .get("id")
                .is_some_and(|actual| json_request_ids_match(actual, id))
                && (value.get("result").is_some() || value.get("error").is_some())
        })
    })
}

fn json_request_ids_match(left: &serde_json::Value, right: &serde_json::Value) -> bool {
    left == right
        || (RequestId::from_json(left)
            .is_some_and(|left| Some(left) == RequestId::from_json(right)))
        || match (left, right) {
            (serde_json::Value::Number(number), serde_json::Value::String(value))
            | (serde_json::Value::String(value), serde_json::Value::Number(number)) => number
                .as_i64()
                .is_some_and(|number| value.parse::<i64>() == Ok(number)),
            _ => false,
        }
}

/// Whether a `Content-Type` value names the SSE media type. Type and subtype
/// compare case-insensitively (RFC 9110, section 8.3.1) and parameters are
/// ignored, so a value that only contains the name does not match (#1621).
fn is_event_stream_media_type(content_type: &str) -> bool {
    content_type
        .split(';')
        .next()
        .is_some_and(|essence| essence.trim().eq_ignore_ascii_case("text/event-stream"))
}

/// Whether a POST response body has to be read as an SSE stream.
fn response_is_sse(response: &reqwest::Response) -> bool {
    response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .is_some_and(is_event_stream_media_type)
}

fn extract_json_messages(body: &str) -> Vec<String> {
    // A BOM ahead of the body would defeat both the SSE sniff below and the
    // JSON parse after it (#1303).
    let trimmed = crate::framing::clean_input_line(body);
    if trimmed.is_empty() {
        return Vec::new();
    }

    // Heuristic: SSE bodies start with "event:" or "data:" or "id:" or ":"
    let looks_like_sse = trimmed.starts_with("event:")
        || trimmed.starts_with("data:")
        || trimmed.starts_with("id:")
        || trimmed.starts_with(':');

    if looks_like_sse {
        // The body is already fully in memory here, so no event-size cap
        // applies: an unlimited parser never returns an error.
        let mut parser = SseParser::new();
        let events = parser.feed(body.as_bytes()).unwrap_or_default();
        events.into_iter().map(|e| e.data).collect()
    } else {
        vec![trimmed.to_string()]
    }
}

/// What a stream says to do with the resume cursor (`Last-Event-ID`).
///
/// A block with no ID field says nothing and leaves the cursor alone, which
/// is the absence of a change rather than a variant here.
#[derive(Debug, Clone, PartialEq, Eq)]
enum CursorChange {
    /// An explicit empty ID (`id:`, `id: ` or a bare `id` line): forget the
    /// cursor, so the next reconnect sends no `Last-Event-ID`.
    Clear,
    /// A nonempty ID: resume after it.
    Set(String),
}

/// Write a cursor change reported by [`SseParser`] to the shared cursor.
async fn apply_cursor_change(cursor: &RwLock<Option<String>>, change: Option<CursorChange>) {
    match change {
        Some(CursorChange::Set(id)) => *cursor.write().await = Some(id),
        Some(CursorChange::Clear) => *cursor.write().await = None,
        None => {}
    }
}

/// A parsed SSE event.
#[derive(Debug)]
struct SseEvent {
    /// The cursor change in effect when this event was dispatched: the one
    /// from its own block if that block has an ID field, otherwise the one
    /// from the ID-only blocks since the previous event, if any. `None`
    /// keeps the cursor as it is.
    cursor: Option<CursorChange>,
    /// Event data (from `data:` lines, joined with newlines).
    data: String,
    /// Server-requested retry delay in milliseconds (from `retry:` line).
    retry: Option<u64>,
}

/// The UTF-8 byte order mark, stripped once from the start of a stream.
const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";

/// Incremental SSE parser.
///
/// Takes the body as raw bytes, in whatever chunks the network delivers,
/// and buffers an incomplete line across `feed()` calls. Lines are split
/// at the byte level on CR, LF, or CRLF (all ASCII, so a terminator can
/// never fall inside a multibyte UTF-8 sequence) and each line is decoded
/// only once it is complete. A code point split across two chunks is
/// therefore decoded intact; decoding each chunk on its own would turn
/// both halves into U+FFFD (#1653).
///
/// Bytes inside a complete line that are not valid UTF-8 are decoded
/// lossily, each invalid sequence becoming U+FFFD, as they were before
/// this parser took bytes.
///
/// When constructed with [`with_limit`](Self::with_limit), a single event
/// whose buffered size in bytes exceeds the limit terminates parsing with
/// [`Error::SseEventTooLarge`] instead of growing without bound
/// (rmcp #970 analog).
///
/// The ID field is reported apart from events (#1806). A block's ID is
/// absent, explicitly empty, or nonempty, and at the blank line that ends
/// the block the last two become a pending [`CursorChange`]. The next event
/// carries the pending change; one left over after the last event of a
/// `feed` call is collected with
/// [`take_cursor_change`](Self::take_cursor_change). A block with only an
/// ID field therefore moves the cursor without producing an event, and a
/// block that is never terminated changes nothing.
struct SseParser {
    /// Bytes of the current, unterminated line (when a chunk ends mid-line).
    buffer: Vec<u8>,
    /// The ID field of the block being parsed: `None` while absent.
    current_id: Option<CursorChange>,
    /// Bytes of `current_id`, counted toward the event-size limit.
    id_len: usize,
    /// The change recorded by terminated blocks and not yet handed out.
    pending_cursor: Option<CursorChange>,
    /// The size of the event that exceeded the limit, once one has. Every
    /// later `feed` returns the error.
    failed: Option<usize>,
    current_data: Vec<String>,
    current_retry: Option<u64>,
    /// Total bytes across `current_data` lines, tracked incrementally.
    data_len: usize,
    /// Maximum buffered size for a single event.
    max_event_size: usize,
    /// Whether the start of the stream is still undecided: no byte has
    /// arrived yet, or only a prefix of a BOM has.
    ///
    /// A BOM is only a BOM at the very start of the stream; the same bytes
    /// later in it are a zero-width no-break space inside someone's data
    /// (#1303). Its three bytes can arrive in separate chunks.
    at_stream_start: bool,
    /// The last line ended with a CR that was the final byte of its chunk.
    ///
    /// An LF opening the next chunk is the second half of that CRLF, not
    /// an empty line of its own (which would end the event early).
    pending_cr: bool,
}

impl SseParser {
    /// Create a parser with no event-size limit.
    fn new() -> Self {
        Self::with_limit(usize::MAX)
    }

    /// Create a parser that rejects events buffering more than
    /// `max_event_size` bytes.
    fn with_limit(max_event_size: usize) -> Self {
        Self {
            buffer: Vec::new(),
            current_id: None,
            id_len: 0,
            pending_cursor: None,
            failed: None,
            current_data: Vec::new(),
            current_retry: None,
            data_len: 0,
            max_event_size,
            at_stream_start: true,
            pending_cr: false,
        }
    }

    /// Feed a chunk of raw body bytes and return any complete events.
    ///
    /// Returns [`Error::SseEventTooLarge`] when a single event exceeds the
    /// configured limit: its ID and data bytes together, checked at every
    /// complete line so the result does not depend on where a chunk ends,
    /// or those plus the bytes of its unterminated line.
    ///
    /// Events completed before the oversized one are still returned, with
    /// the cursor changes they carry, so a reply that shares a chunk with
    /// an oversized event is not lost. The error then comes from the next
    /// call, and from every call after it. When no event was completed, the
    /// error is returned at once. Either way, cursor changes not carried by
    /// a returned event are dropped.
    fn feed(&mut self, chunk: &[u8]) -> Result<Vec<SseEvent>> {
        if let Some(size) = self.failed {
            return Err(self.too_large(size));
        }
        let mut chunk = chunk;
        if self.pending_cr && !chunk.is_empty() {
            self.pending_cr = false;
            if chunk[0] == b'\n' {
                chunk = &chunk[1..];
            }
        }
        self.buffer.extend_from_slice(chunk);

        // A leading BOM would make the first field name unrecognisable, so an
        // event whose first line is `data:` would be dropped whole (#1303).
        if self.at_stream_start {
            if self.buffer.len() < UTF8_BOM.len() && UTF8_BOM.starts_with(&self.buffer) {
                // Nothing yet, or the first bytes of what may be a BOM: wait
                // for the bytes that decide it.
                return Ok(Vec::new());
            }
            self.at_stream_start = false;
            if self.buffer.starts_with(UTF8_BOM) {
                self.buffer.drain(..UTF8_BOM.len());
            }
        }

        let mut events = Vec::new();
        let mut failed = None;

        // Process complete lines
        let mut start = 0;
        while let Some(offset) = self.buffer[start..]
            .iter()
            .position(|&b| b == b'\n' || b == b'\r')
        {
            let end = start + offset;
            let mut next = end + 1;
            if self.buffer[end] == b'\r' {
                match self.buffer.get(next) {
                    Some(b'\n') => next += 1,
                    Some(_) => {}
                    None => self.pending_cr = true,
                }
            }
            let line = String::from_utf8_lossy(&self.buffer[start..end]).into_owned();
            start = next;
            self.process_line(&line, &mut events);
            // Check the block in progress at every complete line, before
            // the blank line that would dispatch it. Leaving this to the
            // check below would let an oversized block through whenever it
            // ends within the same chunk, so the same bytes would pass or
            // fail depending on where the chunks fell.
            let size = self.id_len + self.data_len;
            if size > self.max_event_size {
                failed = Some(size);
                break;
            }
        }

        if failed.is_none() {
            self.buffer.drain(..start);

            // Everything still buffered belongs to a single unfinished
            // event (or an unfinished line of one). Cap it so a server that
            // never terminates an event can't grow the buffers without
            // bound.
            let buffered = self.buffer.len() + self.data_len + self.id_len;
            if buffered > self.max_event_size {
                failed = Some(buffered);
            }
        }

        if let Some(size) = failed {
            self.failed = Some(size);
            self.pending_cursor = None;
            if events.is_empty() {
                return Err(self.too_large(size));
            }
            // Hand over what was complete before the oversized event; the
            // next call reports the error.
        }

        Ok(events)
    }

    /// Take the cursor change recorded by blocks that ended after the last
    /// event `feed` returned, if any.
    fn take_cursor_change(&mut self) -> Option<CursorChange> {
        self.pending_cursor.take()
    }

    fn too_large(&self, size: usize) -> Error {
        Error::SseEventTooLarge {
            size,
            limit: self.max_event_size,
        }
    }

    /// Apply the value of one `id` field to the block in progress.
    fn set_id(&mut self, value: &str) {
        // Explicit empty is decided before any trimming: nothing is left
        // once at most one leading space is removed.
        if value.strip_prefix(' ').unwrap_or(value).is_empty() {
            self.current_id = Some(CursorChange::Clear);
            self.id_len = 0;
            return;
        }
        let id = value.trim();
        // Ignore a whitespace-only value, and one that could not be sent
        // back as `Last-Event-ID` (U+0000 per the SSE grammar, or any other
        // byte an HTTP header value cannot hold), so a stored cursor never
        // breaks the reconnect request. The check is the one the request
        // builder applies to a string header value, which also turns down
        // non-ASCII text.
        if id.is_empty() || id.contains('\0') || reqwest::header::HeaderValue::from_str(id).is_err()
        {
            return;
        }
        self.id_len = id.len();
        self.current_id = Some(CursorChange::Set(id.to_string()));
    }

    /// Apply one complete, decoded line to the event in progress, pushing
    /// the event onto `events` when the line ends it.
    fn process_line(&mut self, line: &str, events: &mut Vec<SseEvent>) {
        if line.is_empty() {
            // Empty line = end of event. A block with an ID field replaces
            // any change still pending from earlier ID-only blocks.
            if let Some(change) = self.current_id.take() {
                self.pending_cursor = Some(change);
            }
            self.id_len = 0;
            if !self.current_data.is_empty() || self.current_retry.is_some() {
                events.push(SseEvent {
                    cursor: self.pending_cursor.take(),
                    data: self.current_data.join("\n"),
                    retry: self.current_retry.take(),
                });
                self.current_data.clear();
                self.data_len = 0;
            }
            self.current_retry = None;
        } else if line == "id" {
            // A line with no colon is a field name with an empty value.
            self.set_id("");
        } else if let Some(value) = line.strip_prefix("id:") {
            self.set_id(value);
        } else if let Some(value) = line.strip_prefix("data:") {
            let data = value.trim().to_string();
            self.data_len += data.len();
            self.current_data.push(data);
        } else if let Some(value) = line.strip_prefix("retry:") {
            self.current_retry = value.trim().parse().ok();
        }
        // Lines starting with ':' are comments (keep-alive) -- ignored
        // Lines starting with 'event:' are event types -- ignored (we only care about data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn listener_failure_follows_the_messages_already_in_the_queue() {
        let mut transport = HttpClientTransport::new("http://localhost");
        transport.spawn_listener(async {
            Err(ListenerFailure {
                error: Error::SessionExpired,
                disconnect: true,
            })
        });
        assert!(!transport.has_pending_session_failure());
        let listener = transport.sse_task.as_ref().unwrap();
        tokio::time::timeout(Duration::from_secs(1), async {
            while !listener.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        // Reported as soon as the listener fails, before recv observes it.
        assert!(transport.has_pending_session_failure());

        let first = r#"{"jsonrpc":"2.0","method":"notifications/tools/list_changed"}"#;
        let second = r#"{"jsonrpc":"2.0","id":1,"result":{}}"#;
        for frame in [first, second] {
            transport
                .queue_incoming(TransportEvent::Message(frame.to_owned()))
                .await
                .unwrap();
        }
        assert_eq!(transport.recv().await.unwrap().as_deref(), Some(first));
        assert!(transport.is_connected());
        assert!(transport.has_pending_session_failure());
        assert!(transport.replacing_expired_listener);

        // A POST response queued after the failure was observed cannot
        // extend the drain or get delivered ahead of the error.
        let later = r#"{"jsonrpc":"2.0","id":2,"result":{}}"#;
        transport
            .queue_incoming(TransportEvent::Message(later.to_owned()))
            .await
            .unwrap();
        assert_eq!(transport.recv().await.unwrap().as_deref(), Some(second));
        assert!(transport.is_connected());
        assert!(matches!(transport.recv().await, Err(Error::SessionExpired)));
        assert!(!transport.is_connected());
        assert!(!transport.has_pending_session_failure());
        assert_eq!(transport.recv().await.unwrap().as_deref(), Some(later));
    }

    /// Records the list-changed notifications the client delivers.
    #[derive(Clone, Default)]
    struct Delivered(Arc<std::sync::Mutex<Vec<&'static str>>>);

    #[async_trait]
    impl crate::client::ClientHandler for Delivered {
        async fn on_notification(&self, notification: crate::client::ServerNotification) {
            use crate::client::ServerNotification;
            self.0.lock().unwrap().push(match notification {
                ServerNotification::ToolsListChanged => "tools",
                ServerNotification::ResourcesListChanged => "resources",
                ServerNotification::PromptsListChanged => "prompts",
                _ => "other",
            });
        }
    }

    /// A wrapper that forwards every method to the transport it holds.
    struct Forwarding<T>(T);

    #[async_trait]
    impl<T: ClientTransport> ClientTransport for Forwarding<T> {
        async fn send(&mut self, message: &str) -> Result<()> {
            self.0.send(message).await
        }

        async fn recv(&mut self) -> Result<Option<String>> {
            self.0.recv().await
        }

        async fn recv_event(&mut self) -> Result<Option<TransportEvent>> {
            self.0.recv_event().await
        }

        fn has_pending_session_failure(&self) -> bool {
            self.0.has_pending_session_failure()
        }

        fn is_connected(&self) -> bool {
            self.0.is_connected()
        }

        async fn close(&mut self) -> Result<()> {
            self.0.close().await
        }

        async fn reset_session(&mut self) {
            self.0.reset_session().await;
        }

        async fn end_session(&mut self) {
            self.0.end_session().await;
        }

        async fn cancel_request(&mut self, request_id: &RequestId) -> Result<()> {
            self.0.cancel_request(request_id).await
        }

        fn supports_session_recovery(&self) -> bool {
            self.0.supports_session_recovery()
        }
    }

    /// The listener has failed with a backlog queued, and a session reset is
    /// already waiting when the message loop first runs. Before #1774 the
    /// loop chose between the two at random, and a reset that went first
    /// discarded the backlog, so one round is not evidence: repeat it.
    async fn backlog_is_delivered_ahead_of_a_waiting_reset<T: ClientTransport>(
        wrap: fn(HttpClientTransport) -> T,
    ) {
        const BACKLOG: [&str; 3] = ["tools", "resources", "prompts"];

        for round in 0..200 {
            let mut transport = HttpClientTransport::new("http://localhost");
            for kind in BACKLOG {
                let frame =
                    format!(r#"{{"jsonrpc":"2.0","method":"notifications/{kind}/list_changed"}}"#);
                transport
                    .queue_incoming(TransportEvent::Message(frame))
                    .await
                    .unwrap();
            }
            transport.spawn_listener(async {
                Err(ListenerFailure {
                    error: Error::SessionExpired,
                    disconnect: false,
                })
            });
            let listener = transport.sse_task.as_ref().unwrap();
            while !listener.is_finished() {
                tokio::task::yield_now().await;
            }
            let transport = wrap(transport);
            // Reported before recv_event has polled the finished listener.
            assert!(transport.has_pending_session_failure());

            let delivered = Delivered::default();
            let client =
                crate::client::McpClient::connect_with_handler(transport, delivered.clone())
                    .await
                    .unwrap();
            let (done_tx, done_rx) = tokio::sync::oneshot::channel();
            client
                .session
                .command_tx
                .try_send(crate::client::LoopCommand::ResetSession {
                    end_on_server: false,
                    done_tx,
                })
                .ok()
                .unwrap();

            tokio::time::timeout(Duration::from_secs(5), done_rx)
                .await
                .expect("the reset runs once the backlog is handled")
                .unwrap();
            assert_eq!(*delivered.0.lock().unwrap(), BACKLOG, "round {round}");
        }
    }

    #[tokio::test]
    async fn a_waiting_reset_does_not_discard_the_listener_backlog() {
        backlog_is_delivered_ahead_of_a_waiting_reset(|transport| transport).await;
    }

    #[tokio::test]
    async fn a_forwarding_wrapper_keeps_the_listener_backlog_ahead_of_a_reset() {
        backlog_is_delivered_ahead_of_a_waiting_reset(Forwarding).await;
    }
    #[cfg(all(feature = "oauth-client", feature = "http"))]
    use crate::client::{
        OAuthAuthorizationAction, OAuthAuthorizationFlow, OAuthAuthorizationHandler,
        OAuthAuthorizationRequest, OAuthRedirectPolicy,
    };

    // =========================================================================
    // 401 re-authentication (#1370)
    // =========================================================================

    /// A provider that caches one token and only mints another after
    /// `invalidate`, which is what a real caching provider does and what makes
    /// re-sending a rejected token possible in the first place.
    #[cfg(all(feature = "oauth-client", feature = "http"))]
    #[derive(Clone, Default)]
    struct CachingProvider {
        minted: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        invalidated: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        cached: std::sync::Arc<tokio::sync::RwLock<Option<String>>>,
    }

    #[cfg(all(feature = "oauth-client", feature = "http"))]
    #[async_trait::async_trait]
    impl TokenProvider for CachingProvider {
        async fn get_token(&self) -> std::result::Result<String, OAuthClientError> {
            use std::sync::atomic::Ordering;
            if let Some(token) = self.cached.read().await.clone() {
                return Ok(token);
            }
            let mut cached = self.cached.write().await;
            if let Some(token) = cached.clone() {
                return Ok(token);
            }
            let token = format!("token-{}", self.minted.fetch_add(1, Ordering::SeqCst));
            *cached = Some(token.clone());
            Ok(token)
        }

        async fn invalidate(&self) {
            use std::sync::atomic::Ordering;
            self.invalidated.fetch_add(1, Ordering::SeqCst);
            *self.cached.write().await = None;
        }
    }

    /// Stands in for a provider that has not overridden `invalidate`: it can
    /// never replace its token, so the retry must stop rather than loop.
    #[cfg(feature = "oauth-client")]
    #[derive(Clone)]
    struct StuckProvider;

    #[cfg(feature = "oauth-client")]
    #[async_trait::async_trait]
    impl TokenProvider for StuckProvider {
        async fn get_token(&self) -> std::result::Result<String, OAuthClientError> {
            Ok("stale".to_string())
        }
    }

    /// A server that rejects `token-0` and `stale` with a `401` Bearer
    /// challenge and accepts anything else, so recovery shows up as a status
    /// change. `challenge` controls whether the `WWW-Authenticate` header is
    /// present at all.
    #[cfg(all(feature = "oauth-client", feature = "http"))]
    async fn unauthorizing_server(
        challenge: bool,
        seen: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        use axum::http::{HeaderMap, StatusCode};
        use axum::response::IntoResponse;
        use std::sync::atomic::Ordering;

        let app = axum::Router::new().route(
            "/",
            axum::routing::post(move |headers: HeaderMap| {
                let seen = seen.clone();
                async move {
                    seen.fetch_add(1, Ordering::SeqCst);
                    let accepted = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .is_some_and(|v| v != "Bearer token-0" && v != "Bearer stale");
                    if accepted {
                        return (StatusCode::OK, "{}").into_response();
                    }
                    if challenge {
                        (
                            StatusCode::UNAUTHORIZED,
                            [(
                                "www-authenticate",
                                r#"Bearer error="invalid_token", error_description="expired""#,
                            )],
                            "",
                        )
                            .into_response()
                    } else {
                        (StatusCode::UNAUTHORIZED, "").into_response()
                    }
                }
            }),
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (url, handle)
    }

    /// Drive `send_http_request` with an already-authorized request, the way
    /// the transport does.
    #[cfg(all(feature = "oauth-client", feature = "http"))]
    async fn send_with(
        url: &str,
        provider: std::sync::Arc<dyn TokenProvider>,
    ) -> reqwest::StatusCode {
        let token = provider.get_token().await.unwrap();
        let request = reqwest::Client::new()
            .post(url)
            .headers(bearer_headers(&token).unwrap());
        match send_http_request(request, url, "tools/call", Some(provider), None, 0).await {
            Ok(response) => response.status(),
            Err(_) => panic!("the request itself must not fail"),
        }
    }

    /// #1370: the reported case. An expired token is discarded and replaced
    /// rather than re-sent.
    #[cfg(all(feature = "oauth-client", feature = "http"))]
    #[tokio::test]
    async fn a_401_challenge_replaces_the_rejected_token_and_retries() {
        use std::sync::atomic::Ordering;
        let seen = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (url, _server) = unauthorizing_server(true, seen.clone()).await;
        let provider = CachingProvider::default();

        let status = send_with(&url, std::sync::Arc::new(provider.clone())).await;

        assert_eq!(status, reqwest::StatusCode::OK, "the retry must succeed");
        assert_eq!(
            provider.invalidated.load(Ordering::SeqCst),
            1,
            "without discarding it, the retry re-sends the rejected token"
        );
        assert_eq!(provider.minted.load(Ordering::SeqCst), 2);
        assert_eq!(seen.load(Ordering::SeqCst), 2, "exactly one retry");
    }

    /// The bound. A provider that cannot replace its token must not turn a
    /// `401` into a retry loop.
    #[cfg(all(feature = "oauth-client", feature = "http"))]
    #[tokio::test]
    async fn a_provider_that_cannot_re_authenticate_stops_after_one_retry() {
        use std::sync::atomic::Ordering;
        let seen = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (url, _server) = unauthorizing_server(true, seen.clone()).await;

        let status = send_with(&url, std::sync::Arc::new(StuckProvider)).await;

        assert_eq!(status, reqwest::StatusCode::UNAUTHORIZED);
        assert_eq!(
            seen.load(Ordering::SeqCst),
            2,
            "one original and one retry, and no more"
        );
    }

    /// A bare `401` with no challenge is somebody else's, commonly an
    /// intermediary. Retrying it would spend a token fetch on a server that
    /// never asked for one.
    #[cfg(all(feature = "oauth-client", feature = "http"))]
    #[tokio::test]
    async fn a_401_without_a_challenge_is_not_retried() {
        use std::sync::atomic::Ordering;
        let seen = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (url, _server) = unauthorizing_server(false, seen.clone()).await;
        let provider = CachingProvider::default();

        let status = send_with(&url, std::sync::Arc::new(provider.clone())).await;

        assert_eq!(status, reqwest::StatusCode::UNAUTHORIZED);
        assert_eq!(seen.load(Ordering::SeqCst), 1, "no retry");
        assert_eq!(provider.invalidated.load(Ordering::SeqCst), 0);
    }

    /// `invalidate` defaults to doing nothing, so a provider written before it
    /// existed still compiles and still behaves as it did.
    #[cfg(feature = "oauth-client")]
    #[tokio::test]
    async fn invalidate_defaults_to_a_no_op() {
        let provider = StuckProvider;
        provider.invalidate().await;
        assert_eq!(provider.get_token().await.unwrap(), "stale");
    }

    // =========================================================================
    // #1467: a real auth-code provider reauthorizes through invalidate()
    // =========================================================================

    /// Percent-decode an `application/x-www-form-urlencoded` body. `urlencoding`
    /// is already a required dependency of `oauth-client`, so this avoids
    /// pulling in `axum`'s `form` extractor (and `serde_urlencoded`) just for
    /// one test fixture.
    #[cfg(all(feature = "oauth-client", feature = "http"))]
    fn parse_form_body(body: &[u8]) -> HashMap<String, String> {
        String::from_utf8_lossy(body)
            .split('&')
            .filter(|pair| !pair.is_empty())
            .filter_map(|pair| {
                let mut parts = pair.splitn(2, '=');
                let key = urlencoding::decode(parts.next()?).ok()?.into_owned();
                let value = urlencoding::decode(parts.next().unwrap_or(""))
                    .ok()?
                    .into_owned();
                Some((key, value))
            })
            .collect()
    }

    /// One axum app standing in for both the protected resource and its
    /// authorization server, so [`OAuthAuthorizationFlow`] can discover,
    /// authorize, and refresh against real HTTP rather than a mock
    /// [`OAuthHttpClient`]. `/mcp` rejects everything except
    /// `refreshed-access-token`, so a successful retry proves the whole
    /// invalidate-then-refresh path rather than just that a token exists.
    #[cfg(all(feature = "oauth-client", feature = "http"))]
    async fn spawn_resource_server_fixture()
    -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use axum::body::Bytes;
        use axum::http::{HeaderMap, StatusCode};
        use axum::response::IntoResponse;
        use std::sync::atomic::Ordering;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let seen = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let mcp_base = base.clone();
        let mcp_seen = seen.clone();
        let prm_base = base.clone();
        let as_base = base.clone();

        let app = axum::Router::new()
            .route(
                "/mcp",
                axum::routing::post(move |headers: HeaderMap| {
                    let seen = mcp_seen.clone();
                    let base = mcp_base.clone();
                    async move {
                        seen.fetch_add(1, Ordering::SeqCst);
                        let accepted = headers
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .is_some_and(|v| v == "Bearer refreshed-access-token");
                        if accepted {
                            return (StatusCode::OK, "{}").into_response();
                        }
                        (
                            StatusCode::UNAUTHORIZED,
                            [(
                                "www-authenticate",
                                format!(
                                    r#"Bearer error="invalid_token", resource_metadata="{base}/.well-known/oauth-protected-resource""#
                                ),
                            )],
                            "",
                        )
                            .into_response()
                    }
                }),
            )
            .route(
                "/.well-known/oauth-protected-resource",
                axum::routing::get(move || {
                    let base = prm_base.clone();
                    async move {
                        axum::Json(serde_json::json!({
                            "resource": format!("{base}/mcp"),
                            "authorization_servers": [format!("{base}/as")],
                            "scopes_supported": ["mcp.scope"]
                        }))
                    }
                }),
            )
            .route(
                "/.well-known/oauth-authorization-server/as",
                axum::routing::get(move || {
                    let base = as_base.clone();
                    async move {
                        axum::Json(serde_json::json!({
                            "issuer": format!("{base}/as"),
                            "authorization_endpoint": format!("{base}/as/authorize"),
                            "token_endpoint": format!("{base}/as/token"),
                            "code_challenge_methods_supported": ["S256"],
                            "token_endpoint_auth_methods_supported": ["none"]
                        }))
                    }
                }),
            )
            .route(
                "/as/token",
                axum::routing::post(move |body: Bytes| async move {
                    let fields = parse_form_body(&body);
                    match fields.get("grant_type").map(String::as_str) {
                        Some("authorization_code") => axum::Json(serde_json::json!({
                            "access_token": "initial-access-token",
                            "token_type": "Bearer",
                            "expires_in": 3600,
                            "refresh_token": "refresh-token-1",
                            "scope": "mcp.scope"
                        }))
                        .into_response(),
                        Some("refresh_token") => axum::Json(serde_json::json!({
                            "access_token": "refreshed-access-token",
                            "token_type": "Bearer",
                            "expires_in": 3600,
                            "scope": "mcp.scope"
                        }))
                        .into_response(),
                        other => (
                            StatusCode::BAD_REQUEST,
                            format!("unexpected grant_type: {other:?}"),
                        )
                            .into_response(),
                    }
                }),
            );

        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (base, seen)
    }

    /// Returns [`OAuthAuthorizationAction::CallbackUrl`] immediately with a
    /// synthetic authorization code, so the flow completes without an actual
    /// browser redirect or loopback listener.
    #[cfg(all(feature = "oauth-client", feature = "http"))]
    #[derive(Clone, Default)]
    struct ImmediateCallbackHandler;

    #[cfg(all(feature = "oauth-client", feature = "http"))]
    #[async_trait::async_trait]
    impl OAuthAuthorizationHandler for ImmediateCallbackHandler {
        async fn authorize(
            &self,
            request: OAuthAuthorizationRequest,
        ) -> std::result::Result<OAuthAuthorizationAction, OAuthClientError> {
            let authorization_url = reqwest::Url::parse(&request.authorization_url).unwrap();
            let state = authorization_url
                .query_pairs()
                .find(|(name, _)| name == "state")
                .unwrap()
                .1
                .into_owned();
            let mut callback = reqwest::Url::parse(&request.redirect_uri).unwrap();
            callback
                .query_pairs_mut()
                .append_pair("code", "authorization-code")
                .append_pair("state", &state)
                .append_pair("iss", &request.issuer);
            Ok(OAuthAuthorizationAction::CallbackUrl(callback.to_string()))
        }
    }

    /// #1467 end-to-end: a real [`OAuthAuthorizationFlow`] behind the HTTP
    /// transport. The resource server 401s the token minted by the initial
    /// code exchange; the fix under test is that `invalidate()` now marks it
    /// unusable so `get_token()` performs an RFC 6749 refresh instead of
    /// handing back the same rejected token, and the retry succeeds.
    ///
    /// This exercises the real provider rather than a mock `TokenProvider`
    /// (unlike `a_401_challenge_replaces_the_rejected_token_and_retries`, which
    /// only proves the transport calls `invalidate()` before retrying, not that
    /// a real provider does anything useful when it does).
    ///
    /// `OAuthAuthorizationCode` is not used here instead: its only public entry
    /// point drives a real loopback callback listener (`start()` /
    /// `wait_for_callback()`), which has no existing test scaffolding to reuse
    /// across this module boundary and would not exercise anything beyond what
    /// this test and the provider-level refresh tests in `oauth_authcode.rs`
    /// already cover. `OAuthAuthorizationFlow` reaches the same real
    /// discovery/token-exchange/refresh code through its `CallbackUrl`
    /// authorization action, which completes without a real redirect.
    #[cfg(all(feature = "oauth-client", feature = "http"))]
    #[tokio::test]
    async fn a_real_auth_code_flow_provider_reauthorizes_through_invalidate() {
        use std::sync::atomic::Ordering;

        let (base, seen) = spawn_resource_server_fixture().await;
        let resource = format!("{base}/mcp");

        let flow = OAuthAuthorizationFlow::builder(&resource)
            .redirect_policy(OAuthRedirectPolicy::fixed(format!("{base}/callback")))
            .pre_registered_client("test-client", None)
            .authorization_handler(ImmediateCallbackHandler)
            .build()
            .unwrap();

        flow.authorize(["mcp.scope"]).await.unwrap();
        assert_eq!(
            flow.get_token().await.unwrap(),
            "initial-access-token",
            "sanity: the code exchange installed the token the fixture rejects"
        );

        let status = send_with(&resource, std::sync::Arc::new(flow.clone())).await;

        assert_eq!(status, reqwest::StatusCode::OK, "the retry must succeed");
        assert_eq!(
            flow.get_token().await.unwrap(),
            "refreshed-access-token",
            "invalidate() must have caused get_token() to refresh"
        );
        assert_eq!(
            seen.load(Ordering::SeqCst),
            3,
            "discovery probe, rejected first attempt, successful retry"
        );
    }

    // =========================================================================
    // Drop / session teardown (#1479)
    // =========================================================================

    /// Dropping a transport outside any Tokio runtime must not panic, even
    /// when it has a session id set, which is the one path that would
    /// otherwise try to spawn the teardown `DELETE`.
    #[test]
    fn drop_outside_a_runtime_does_not_panic() {
        let mut transport = HttpClientTransport::new("http://127.0.0.1:1");
        transport.session_id = Some("session-outside-runtime".to_string());
        transport
            .protocol_version
            .send_replace(Some(crate::protocol::LATEST_PROTOCOL_VERSION.to_string()));
        drop(transport);
    }

    // =========================================================================
    // SseParser tests
    // =========================================================================

    #[test]
    fn test_parse_complete_event() {
        let mut parser = SseParser::new();
        let events = parser
            .feed(b"id: 1\nevent: message\ndata: {\"hello\":\"world\"}\n\n")
            .unwrap();

        assert_eq!(events.len(), 1);
        assert_eq!(events[0].cursor, Some(CursorChange::Set("1".to_string())));
        assert_eq!(events[0].data, "{\"hello\":\"world\"}");
    }

    /// #1303: a BOM ahead of the stream makes the first field name
    /// unrecognisable, so an event opening with `data:` is dropped whole.
    #[test]
    fn test_parse_strips_a_bom_at_the_start_of_the_stream() {
        let mut parser = SseParser::new();
        let events = parser
            .feed("\u{feff}data: {\"hello\":\"world\"}\n\n".as_bytes())
            .unwrap();

        assert_eq!(events.len(), 1, "the opening event must survive a BOM");
        assert_eq!(events[0].data, "{\"hello\":\"world\"}");
    }

    /// Only at the start. The same bytes later in the stream are a zero-width
    /// no-break space inside someone's data, and altering it would hand the
    /// caller content the server never sent.
    #[test]
    fn test_parse_keeps_a_bom_inside_the_stream() {
        let mut parser = SseParser::new();
        assert!(parser.feed(b"data: first\n\n").unwrap().len() == 1);

        let events = parser.feed("data: \u{feff}second\n\n".as_bytes()).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "\u{feff}second");
    }

    /// #1303: the same gap on the non-streaming path, where a BOM would
    /// defeat both the SSE sniff and the JSON parse behind it.
    #[test]
    fn test_extract_json_messages_strips_a_leading_bom() {
        let json = r#"{"jsonrpc":"2.0","id":1,"result":{}}"#;
        assert_eq!(
            extract_json_messages(&format!("\u{feff}{json}")),
            vec![json.to_string()],
        );

        let sse = extract_json_messages(&format!("\u{feff}data: {json}\n\n"));
        assert_eq!(
            sse,
            vec![json.to_string()],
            "a BOM must not hide an SSE body"
        );
    }

    #[test]
    fn test_parse_multiple_events() {
        let mut parser = SseParser::new();
        let events = parser
            .feed(b"id: 1\ndata: first\n\nid: 2\ndata: second\n\nid: 3\ndata: third\n\n")
            .unwrap();

        assert_eq!(events.len(), 3);
        assert_eq!(events[0].data, "first");
        assert_eq!(events[1].data, "second");
        assert_eq!(events[2].data, "third");
        assert_eq!(events[0].cursor, Some(CursorChange::Set("1".to_string())));
        assert_eq!(events[1].cursor, Some(CursorChange::Set("2".to_string())));
        assert_eq!(events[2].cursor, Some(CursorChange::Set("3".to_string())));
    }

    #[test]
    fn test_parse_partial_chunks() {
        let mut parser = SseParser::new();

        // First chunk: partial event
        let events = parser.feed(b"id: 1\nda").unwrap();
        assert!(events.is_empty());

        // Second chunk: completes the event
        let events = parser.feed(b"ta: hello\n\n").unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].cursor, Some(CursorChange::Set("1".to_string())));
        assert_eq!(events[0].data, "hello");
    }

    #[test]
    fn test_parse_multiline_data() {
        let mut parser = SseParser::new();
        let events = parser
            .feed(b"id: 1\ndata: line1\ndata: line2\ndata: line3\n\n")
            .unwrap();

        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "line1\nline2\nline3");
    }

    #[test]
    fn test_parse_comment_lines() {
        let mut parser = SseParser::new();
        let events = parser
            .feed(b": keep-alive\nid: 1\ndata: hello\n\n")
            .unwrap();

        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "hello");
    }

    #[test]
    fn test_parse_event_without_id() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"data: no-id-event\n\n").unwrap();

        assert_eq!(events.len(), 1);
        assert_eq!(events[0].cursor, None);
        assert_eq!(events[0].data, "no-id-event");
    }

    #[test]
    fn test_empty_data_no_event() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"id: 1\n\n").unwrap();

        // No data lines = no event produced
        assert!(events.is_empty());
    }

    #[test]
    fn test_parse_crlf_line_endings() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"id: 1\r\ndata: crlf\r\n\r\n").unwrap();

        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "crlf");
    }

    #[test]
    fn test_parse_json_data() {
        let mut parser = SseParser::new();
        let json = r#"{"jsonrpc":"2.0","method":"notifications/progress","params":{"token":"t1","progress":50}}"#;
        let input = format!("id: 42\nevent: message\ndata: {}\n\n", json);
        let events = parser.feed(input.as_bytes()).unwrap();

        assert_eq!(events.len(), 1);
        assert_eq!(events[0].cursor, Some(CursorChange::Set("42".to_string())));

        // Verify it's valid JSON
        let parsed: serde_json::Value = serde_json::from_str(&events[0].data).unwrap();
        assert_eq!(parsed["method"], "notifications/progress");
    }

    #[test]
    fn test_event_exceeding_limit_is_rejected() {
        let mut parser = SseParser::with_limit(64);

        // An unterminated data line larger than the limit trips the cap.
        let big = "data: ".to_string() + &"x".repeat(128);
        let err = parser.feed(big.as_bytes()).unwrap_err();
        match err {
            Error::SseEventTooLarge { size, limit } => {
                assert!(size > 64, "size {} should exceed limit", size);
                assert_eq!(limit, 64);
            }
            other => panic!("expected SseEventTooLarge, got {:?}", other),
        }
    }

    #[test]
    fn test_accumulated_data_lines_count_toward_limit() {
        let mut parser = SseParser::with_limit(64);

        // Many complete data lines belonging to one unterminated event.
        let mut result = Ok(Vec::new());
        for _ in 0..10 {
            result = parser.feed(b"data: 0123456789\n");
            if result.is_err() {
                break;
            }
        }
        assert!(matches!(result, Err(Error::SseEventTooLarge { .. })));
    }

    #[test]
    fn test_events_within_limit_pass() {
        let mut parser = SseParser::with_limit(64);
        let events = parser.feed(b"data: hello\n\ndata: world\n\n").unwrap();
        assert_eq!(events.len(), 2);
    }

    /// Feed `input` as two chunks split at `split` and return every event.
    fn feed_split(parser: &mut SseParser, input: &[u8], split: usize) -> Vec<SseEvent> {
        let (a, b) = input.split_at(split);
        let mut events = parser.feed(a).unwrap();
        events.extend(parser.feed(b).unwrap());
        events
    }

    /// #1653: a 2-, 3-, or 4-byte code point split across two chunks, at
    /// every byte offset of the stream, decodes exactly. Decoding each
    /// chunk on its own turned both halves into U+FFFD.
    #[test]
    fn test_code_point_split_at_every_offset_decodes_intact() {
        for (ch, width) in [('\u{e9}', 2), ('\u{6f22}', 3), ('\u{1f600}', 4)] {
            assert_eq!(ch.len_utf8(), width, "test setup");
            let data = format!(r#"{{"text":"a{ch}b"}}"#);
            let input = format!("id: 1\ndata: {data}\n\n");
            for split in 0..=input.len() {
                let mut parser = SseParser::new();
                let events = feed_split(&mut parser, input.as_bytes(), split);
                assert_eq!(events.len(), 1, "{ch:?} split at {split}");
                assert_eq!(events[0].data, data, "{ch:?} split at {split}");
                assert_eq!(events[0].cursor, Some(CursorChange::Set("1".to_string())));
            }
        }
    }

    /// The same, one byte per chunk, so every code point is split at every
    /// one of its internal offsets in a single stream.
    #[test]
    fn test_one_byte_chunks_decode_intact() {
        let data = "\u{e9} \u{6f22}\u{5b57} \u{1f600}";
        let input = format!("data: {data}\r\n\r\ndata: {data}\n\n");
        let mut parser = SseParser::new();
        let mut events = Vec::new();
        for byte in input.as_bytes() {
            events.extend(parser.feed(std::slice::from_ref(byte)).unwrap());
        }
        assert_eq!(events.len(), 2);
        assert!(events.iter().all(|event| event.data == data));
    }

    /// #1303 still holds when the BOM's three bytes arrive in separate
    /// chunks, and an empty first chunk does not use up the stream start.
    #[test]
    fn test_bom_split_across_chunks_is_stripped() {
        let input = "\u{feff}data: {\"hello\":\"world\"}\n\n";
        for split in 0..=input.len() {
            let mut parser = SseParser::new();
            let events = feed_split(&mut parser, input.as_bytes(), split);
            assert_eq!(events.len(), 1, "split at {split}");
            assert_eq!(events[0].data, "{\"hello\":\"world\"}", "split at {split}");
        }

        let mut parser = SseParser::new();
        assert!(parser.feed(b"").unwrap().is_empty());
        assert!(parser.feed(b"\xEF").unwrap().is_empty());
        assert!(parser.feed(b"\xBB").unwrap().is_empty());
        let events = parser.feed(b"\xBFdata: x\n\n").unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "x");
    }

    /// A CR ending one chunk and the LF opening the next are one CRLF, not
    /// two line endings: the empty line between them would end the event
    /// early and split its data in two.
    #[test]
    fn test_crlf_split_across_chunks_is_one_line_ending() {
        let input = "id: 1\r\ndata: a\r\ndata: b\r\n\r\nid: 2\r\ndata: c\r\n\r\n";
        for split in 0..=input.len() {
            let mut parser = SseParser::new();
            let events = feed_split(&mut parser, input.as_bytes(), split);
            assert_eq!(events.len(), 2, "split at {split}");
            assert_eq!(events[0].data, "a\nb", "split at {split}");
            assert_eq!(events[0].cursor, Some(CursorChange::Set("1".to_string())));
            assert_eq!(events[1].data, "c", "split at {split}");
            assert_eq!(events[1].cursor, Some(CursorChange::Set("2".to_string())));
        }
    }

    /// A lone CR is a line ending too (the SSE grammar allows CR, LF, and
    /// CRLF), including when it is the last byte of a chunk.
    #[test]
    fn test_lone_cr_line_endings() {
        let input = "data: a\rdata: b\r\rdata: c\r\r";
        for split in 0..=input.len() {
            let mut parser = SseParser::new();
            let events = feed_split(&mut parser, input.as_bytes(), split);
            let data: Vec<_> = events.iter().map(|e| e.data.as_str()).collect();
            assert_eq!(data, ["a\nb", "c"], "split at {split}");
        }
    }

    /// The event-size limit counts bytes, not characters: fifteen 4-byte
    /// emoji are 15 characters but 60 bytes.
    #[test]
    fn test_event_size_limit_counts_bytes() {
        let emoji = "\u{1f600}";
        let within = format!("data: {}", emoji.repeat(14)); // 62 bytes
        assert!(SseParser::with_limit(64).feed(within.as_bytes()).is_ok());

        let over = format!("data: {}", emoji.repeat(15)); // 66 bytes
        match SseParser::with_limit(64).feed(over.as_bytes()) {
            Err(Error::SseEventTooLarge { size, limit }) => {
                assert_eq!(size, over.len());
                assert_eq!(limit, 64);
            }
            other => panic!("expected SseEventTooLarge, got {other:?}"),
        }

        // Split mid-emoji, the partial line still counts in bytes.
        let mut parser = SseParser::with_limit(64);
        assert!(parser.feed(&over.as_bytes()[..63]).is_ok());
        assert!(matches!(
            parser.feed(&over.as_bytes()[63..]),
            Err(Error::SseEventTooLarge { size: 66, .. })
        ));
    }

    /// Bytes that are not UTF-8 inside a complete line are decoded lossily,
    /// as before the parser took bytes: each invalid sequence becomes one
    /// U+FFFD and the rest of the event survives.
    #[test]
    fn test_invalid_utf8_in_a_complete_line_is_decoded_lossily() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"data: a\xFFb\n\n").unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "a\u{fffd}b");
    }

    // =========================================================================
    // #1806: the resume cursor follows absent, empty, and nonempty IDs
    // =========================================================================

    fn set(id: &str) -> Option<CursorChange> {
        Some(CursorChange::Set(id.to_string()))
    }

    const CLEAR: Option<CursorChange> = Some(CursorChange::Clear);

    /// Feed `chunks` to a parser the way both readers do and return the
    /// cursor they would end with, starting from `initial`, together with
    /// the data of every event.
    fn run_cursor(initial: Option<&str>, chunks: &[&[u8]]) -> (Option<String>, Vec<String>) {
        let mut parser = SseParser::new();
        let mut cursor = initial.map(str::to_string);
        let mut data = Vec::new();
        let apply = |cursor: &mut Option<String>, change| match change {
            Some(CursorChange::Set(id)) => *cursor = Some(id),
            Some(CursorChange::Clear) => *cursor = None,
            None => {}
        };
        for chunk in chunks {
            for event in parser.feed(chunk).unwrap() {
                apply(&mut cursor, event.cursor);
                data.push(event.data);
            }
            apply(&mut cursor, parser.take_cursor_change());
        }
        (cursor, data)
    }

    /// An event carries the change of its own block: none without an ID
    /// field, a clear for an explicit empty one, a set for a nonempty one.
    #[test]
    fn test_id_is_absent_empty_or_nonempty_per_block() {
        let mut parser = SseParser::new();
        let events = parser
            .feed(b"data: a\n\nid:\ndata: b\n\nid: 7\ndata: c\n\ndata: d\n\n")
            .unwrap();
        let changes: Vec<_> = events.iter().map(|e| e.cursor.clone()).collect();
        assert_eq!(changes, [None, CLEAR, set("7"), None]);
        assert_eq!(parser.take_cursor_change(), None);
    }

    /// Every spelling of an explicit empty ID clears, with or without data
    /// in the block.
    #[test]
    fn test_every_empty_id_spelling_clears() {
        for spelling in ["id:", "id: ", "id"] {
            let (cursor, data) = run_cursor(Some("old"), &[format!("{spelling}\n\n").as_bytes()]);
            assert_eq!(cursor, None, "{spelling:?} alone");
            assert!(data.is_empty(), "{spelling:?} alone produced an event");

            let (cursor, data) = run_cursor(
                Some("old"),
                &[format!("{spelling}\ndata: x\n\n").as_bytes()],
            );
            assert_eq!(cursor, None, "{spelling:?} with data");
            assert_eq!(data, ["x"]);

            let (cursor, _) = run_cursor(
                Some("old"),
                &[format!("data: x\n{spelling}\n\n").as_bytes()],
            );
            assert_eq!(cursor, None, "{spelling:?} after data");
        }
    }

    /// A line that only starts with `id` is some other field.
    #[test]
    fn test_other_fields_starting_with_id_are_not_ids() {
        for line in ["idx", "ids: 5", "identity", " id", "ID:", "Id"] {
            let (cursor, _) = run_cursor(Some("old"), &[format!("{line}\n\n").as_bytes()]);
            assert_eq!(cursor.as_deref(), Some("old"), "{line:?}");
        }
    }

    /// A block with only an ID field gives one cursor change and no event.
    #[test]
    fn test_id_only_block_changes_the_cursor_without_an_event() {
        let mut parser = SseParser::new();
        assert!(parser.feed(b"id: 5\n\n").unwrap().is_empty());
        assert_eq!(parser.take_cursor_change(), set("5"));
        assert_eq!(parser.take_cursor_change(), None, "taken once");

        assert!(parser.feed(b"id:\n\n").unwrap().is_empty());
        assert_eq!(parser.take_cursor_change(), CLEAR);
        assert_eq!(parser.take_cursor_change(), None);
    }

    /// The next event carries the change of the ID-only blocks before it,
    /// the last of them winning, unless its own block has an ID field.
    #[test]
    fn test_event_carries_the_change_of_preceding_id_only_blocks() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"id: 1\n\nid: 2\n\ndata: a\n\n").unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].cursor, set("2"));
        assert_eq!(parser.take_cursor_change(), None);

        let events = parser.feed(b"id: 3\n\nid:\ndata: b\n\nid: 4\n\n").unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].cursor, CLEAR, "the event's own block wins");
        assert_eq!(parser.take_cursor_change(), set("4"));
    }

    /// Within one block the last ID line decides.
    #[test]
    fn test_last_id_line_of_a_block_wins() {
        assert_eq!(run_cursor(Some("old"), &[b"id: a\nid:\n\n"]).0, None);
        assert_eq!(
            run_cursor(Some("old"), &[b"id:\nid: a\n\n"]).0.as_deref(),
            Some("a")
        );
    }

    /// A whitespace-only value is neither a clear nor an ID: the line is
    /// ignored, as it was before #1806.
    #[test]
    fn test_whitespace_only_id_is_ignored() {
        for line in ["id:  ", "id:   ", "id:\t", "id: \t "] {
            let (cursor, _) = run_cursor(Some("old"), &[format!("{line}\n\n").as_bytes()]);
            assert_eq!(cursor.as_deref(), Some("old"), "{line:?}");

            // It does not undo an ID given earlier in the same block.
            let (cursor, _) = run_cursor(Some("old"), &[format!("id: a\n{line}\n\n").as_bytes()]);
            assert_eq!(cursor.as_deref(), Some("a"), "{line:?} after an ID");
        }
    }

    /// An ID that could not be sent back as `Last-Event-ID` is ignored and
    /// the prior cursor kept.
    #[test]
    fn test_nul_and_invalid_header_ids_are_ignored() {
        for id in ["a\0b", "\0", "a\x01b", "a\x7fb", "\x1b[0m", "caf\u{e9}"] {
            let (cursor, data) = run_cursor(Some("old"), &[format!("id: {id}\n\n").as_bytes()]);
            assert_eq!(cursor.as_deref(), Some("old"), "{id:?} alone");
            assert!(data.is_empty());

            let (cursor, data) =
                run_cursor(Some("old"), &[format!("id: {id}\ndata: x\n\n").as_bytes()]);
            assert_eq!(cursor.as_deref(), Some("old"), "{id:?} with data");
            assert_eq!(data, ["x"], "the event itself is still delivered");

            // Nor does it undo a clear given earlier in the same block.
            let (cursor, _) = run_cursor(Some("old"), &[format!("id:\nid: {id}\n\n").as_bytes()]);
            assert_eq!(cursor, None, "{id:?} after a clear");
        }

        // An ID the parser does report converts the way the reconnect
        // request converts it.
        let (cursor, _) = run_cursor(None, &[b"id: a b\tc~!\n\n"]);
        let cursor = cursor.expect("a printable ID is kept");
        assert_eq!(cursor, "a b\tc~!");
        assert!(reqwest::header::HeaderValue::try_from(cursor).is_ok());
    }

    /// A real ID after a clear is set normally.
    #[test]
    fn test_real_id_after_a_clear_is_set() {
        let (cursor, _) = run_cursor(Some("old"), &[b"id:\n\nid: new\n\n"]);
        assert_eq!(cursor.as_deref(), Some("new"));

        let (cursor, _) = run_cursor(Some("old"), &[b"id:\n\n", b"id: new\ndata: x\n\n"]);
        assert_eq!(cursor.as_deref(), Some("new"));

        let (cursor, _) = run_cursor(Some("old"), &[b"id: new\n\nid:\n\n"]);
        assert_eq!(cursor, None);
    }

    /// A block that is not terminated by a blank line records nothing, so a
    /// stream cut one newline early keeps the old cursor.
    #[test]
    fn test_unterminated_block_changes_nothing() {
        for cut in ["id:\n", "id:", "id\n", "id: new\n", "id: new\ndata: x\n"] {
            let (cursor, data) = run_cursor(Some("old"), &[cut.as_bytes()]);
            assert_eq!(cursor.as_deref(), Some("old"), "{cut:?}");
            assert!(data.is_empty(), "{cut:?}");
        }
    }

    /// ID bytes count toward the event-size limit, so an oversized ID is
    /// rejected however it arrives.
    #[test]
    fn test_oversized_id_is_rejected_whole_and_split() {
        let too_large = |result: Result<Vec<SseEvent>>| match result {
            Err(Error::SseEventTooLarge { size, limit }) => {
                assert!(size > limit, "size {size} should exceed limit {limit}");
                assert_eq!(limit, 64);
            }
            other => panic!("expected SseEventTooLarge, got {other:?}"),
        };
        let big = format!("id: {}", "x".repeat(128));

        // Whole, in every state of completion: an unterminated line, a
        // complete line, and a complete block.
        for tail in ["", "\n", "\n\n", "\ndata: x\n\n"] {
            let mut parser = SseParser::with_limit(64);
            too_large(parser.feed(format!("{big}{tail}").as_bytes()));
            assert_eq!(parser.take_cursor_change(), None, "{tail:?}");
        }

        // Split at every byte boundary of a complete block.
        let input = format!("{big}\n\n");
        for split in 1..input.len() {
            let mut parser = SseParser::with_limit(64);
            let (a, b) = input.as_bytes().split_at(split);
            match parser.feed(a) {
                Ok(events) => {
                    assert!(events.is_empty());
                    too_large(parser.feed(b));
                }
                error => too_large(error),
            }
            assert_eq!(parser.take_cursor_change(), None, "split at {split}");
        }

        // An ID and data lines that only exceed the limit together.
        let mut parser = SseParser::with_limit(64);
        assert!(
            parser
                .feed(format!("id: {}\n", "x".repeat(40)).as_bytes())
                .is_ok()
        );
        too_large(parser.feed(format!("data: {}\n", "y".repeat(40)).as_bytes()));

        // Within the limit, and the count starts over with each block.
        let mut parser = SseParser::with_limit(64);
        for _ in 0..4 {
            let block = format!("id: {}\n\n", "x".repeat(60));
            assert!(parser.feed(block.as_bytes()).unwrap().is_empty());
            assert_eq!(parser.take_cursor_change(), set(&"x".repeat(60)));
        }
    }

    /// What one chunk layout of an input produced: the name of the layout,
    /// the data of the events delivered before the size error, the cursor
    /// changes those events carried, and whether the error came.
    type Layout = (String, Vec<String>, Vec<Option<CursorChange>>, bool);

    /// Feed `input` whole and split at every byte boundary.
    fn layouts_until_size_error(limit: usize, input: &[u8]) -> Vec<Layout> {
        let mut layouts = vec![("whole".to_string(), vec![input])];
        for split in 1..input.len() {
            let (a, b) = input.split_at(split);
            layouts.push((format!("split at {split}"), vec![a, b]));
        }
        layouts
            .into_iter()
            .map(|(name, chunks)| {
                let mut parser = SseParser::with_limit(limit);
                let mut data = Vec::new();
                let mut changes = Vec::new();
                let mut failed = false;
                // A final empty chunk stands for whatever the stream sends
                // next, which is when a held error is reported.
                for chunk in chunks.into_iter().chain([&b""[..]]) {
                    match parser.feed(chunk) {
                        Ok(events) => {
                            assert!(!failed, "{name}: events after the error");
                            for event in events {
                                data.push(event.data);
                                changes.push(event.cursor);
                            }
                        }
                        Err(Error::SseEventTooLarge { size, limit: got }) => {
                            assert!(size > limit, "{name}: size {size}");
                            assert_eq!(got, limit, "{name}");
                            failed = true;
                        }
                        Err(other) => panic!("{name}: unexpected {other:?}"),
                    }
                    assert_eq!(
                        if failed {
                            parser.take_cursor_change()
                        } else {
                            None
                        },
                        None,
                        "{name}: a change survived the error"
                    );
                }
                (name, data, changes, failed)
            })
            .collect()
    }

    /// An event completed before an oversized one in the same chunk is
    /// still returned, and the size error follows it. The same bytes split
    /// anywhere give the same events and the same error.
    #[test]
    fn test_events_before_an_oversized_event_survive_in_every_layout() {
        let big = "x".repeat(128);
        let tails = [
            format!("id: {big}\n"),
            format!("id: {big}\n\n"),
            format!("id: {big}"),
            format!("data: {big}\n"),
            format!("data: {big}"),
            format!("id: {big}\ndata: y\n\n"),
        ];
        for tail in tails {
            let input = format!("id: 7\ndata: reply\n\n{tail}");
            for (name, data, changes, failed) in layouts_until_size_error(64, input.as_bytes()) {
                let what = format!("{:?} {name}", &tail[..8]);
                assert_eq!(data, ["reply"], "{what}");
                assert_eq!(changes, [set("7")], "{what}");
                assert!(failed, "{what}: the size error was lost");
            }
        }
    }

    /// Once the limit is exceeded, every later call reports it.
    #[test]
    fn test_size_error_is_reported_by_every_later_feed() {
        let mut parser = SseParser::with_limit(64);
        let input = format!("data: reply\n\nid: {}\n\ndata: late\n\n", "x".repeat(128));
        let events = parser.feed(input.as_bytes()).unwrap();
        assert_eq!(events.len(), 1, "nothing after the oversized block");
        assert_eq!(events[0].data, "reply");
        for chunk in [&b""[..], b"data: more\n\n", b"\n"] {
            assert!(matches!(
                parser.feed(chunk),
                Err(Error::SseEventTooLarge {
                    size: 128,
                    limit: 64
                })
            ));
        }
    }

    /// An ID and data that only exceed the limit together are rejected
    /// before the block is dispatched, whether the block arrives whole or
    /// split, and in either field order.
    #[test]
    fn test_id_plus_data_over_the_limit_is_rejected_in_every_layout() {
        let id = "i".repeat(40);
        let data = "d".repeat(40);
        for block in [
            format!("id: {id}\ndata: {data}\n\n"),
            format!("data: {data}\nid: {id}\n\n"),
            format!("data: {}\nid: {id}\ndata: {}\n\n", &data[..20], &data[20..]),
        ] {
            // Alone: no event, no cursor change, and the error.
            for (name, events, changes, failed) in layouts_until_size_error(64, block.as_bytes()) {
                assert!(events.is_empty(), "{name}: dispatched {events:?}");
                assert!(changes.is_empty(), "{name}");
                assert!(failed, "{name}: passed the limit");
            }

            // After a completed event: that event survives, then the error.
            let input = format!("id: 7\ndata: reply\n\n{block}");
            for (name, events, changes, failed) in layouts_until_size_error(64, input.as_bytes()) {
                assert_eq!(events, ["reply"], "{name}");
                assert_eq!(changes, [set("7")], "{name}");
                assert!(failed, "{name}: passed the limit");
            }
        }

        // Together within the limit, the block is dispatched in every
        // layout. The sizes leave room for the field name of an unterminated
        // line, which counts toward the limit until the line is complete.
        let fits = format!("id: {}\ndata: {}\n\n", &id[..20], &data[..20]);
        for (name, events, changes, failed) in layouts_until_size_error(64, fits.as_bytes()) {
            assert_eq!(events, [&data[..20]], "{name}");
            assert_eq!(changes, [set(&id[..20])], "{name}");
            assert!(!failed, "{name}");
        }
    }

    /// A size error drops the cursor changes of the failing call with its
    /// events.
    #[test]
    fn test_size_error_drops_pending_cursor_changes() {
        let mut parser = SseParser::with_limit(64);
        let input = format!("id: kept-out\n\ndata: {}", "x".repeat(128));
        assert!(matches!(
            parser.feed(input.as_bytes()),
            Err(Error::SseEventTooLarge { .. })
        ));
        assert_eq!(parser.take_cursor_change(), None);
    }

    /// CRLF input split at every byte boundary gives the same cursor and
    /// the same events as the input fed whole.
    #[test]
    fn test_crlf_cursor_is_the_same_at_every_split() {
        let cases: [(&str, Option<&str>, &[&str]); 9] = [
            ("id: 1\r\ndata: a\r\n\r\n", Some("1"), &["a"]),
            ("id: 1\r\ndata: a\r\n\r\nid:\r\n\r\n", None, &["a"]),
            ("id: 1\r\ndata: a\r\n\r\nid: \r\n\r\n", None, &["a"]),
            ("id: 1\r\ndata: a\r\n\r\nid\r\n\r\n", None, &["a"]),
            (
                "id: 1\r\ndata: a\r\n\r\nid:\r\ndata: b\r\n\r\n",
                None,
                &["a", "b"],
            ),
            (
                "id: 1\r\ndata: a\r\n\r\nid\r\ndata: b\r\n\r\n",
                None,
                &["a", "b"],
            ),
            (
                "id: 1\r\ndata: a\r\n\r\nid:\r\n\r\nid: 2\r\ndata: b\r\n\r\n",
                Some("2"),
                &["a", "b"],
            ),
            ("id: 1\r\ndata: a\r\n\r\nid:\r\n", Some("1"), &["a"]),
            ("id:\r\n\r\nid: 3\r\n\r\ndata: a\r\n\r\n", Some("3"), &["a"]),
        ];
        for (input, cursor, data) in cases {
            let bytes = input.as_bytes();
            for split in 0..=bytes.len() {
                let (a, b) = bytes.split_at(split);
                let (got_cursor, got_data) = run_cursor(Some("old"), &[a, b]);
                // The first case sets "1" over "old"; none keeps "old".
                assert_eq!(got_cursor.as_deref(), cursor, "{input:?} split at {split}");
                assert_eq!(got_data, data, "{input:?} split at {split}");
            }

            // One byte per chunk.
            let chunks: Vec<&[u8]> = bytes.chunks(1).collect();
            let (got_cursor, got_data) = run_cursor(Some("old"), &chunks);
            assert_eq!(got_cursor.as_deref(), cursor, "{input:?} bytewise");
            assert_eq!(got_data, data, "{input:?} bytewise");
        }
    }

    /// The buffered-body helper does not read the cursor and still returns
    /// only data.
    #[test]
    fn test_extract_json_messages_ignores_id_only_blocks() {
        assert_eq!(
            extract_json_messages("id: 1\n\nid:\ndata: {}\n\nid\n\n"),
            vec!["{}".to_string()]
        );
    }

    // =========================================================================
    // Config tests
    // =========================================================================

    #[test]
    fn test_default_config() {
        let config = HttpClientConfig::default();
        assert!(config.auto_sse);
        assert_eq!(config.channel_capacity, 256);
        assert_eq!(config.request_timeout, Duration::from_secs(30));
        assert!(config.sse_reconnect);
        assert_eq!(config.sse_reconnect_delay, Duration::from_secs(1));
        assert_eq!(config.max_sse_reconnect_attempts, 5);
        assert!(config.headers.is_empty());
    }

    // =========================================================================
    // Transport constructor tests
    // =========================================================================

    #[test]
    fn test_new_transport() {
        let transport = HttpClientTransport::new("http://localhost:3000");
        assert_eq!(transport.url, "http://localhost:3000");
        assert!(transport.session_id.is_none());
        assert!(transport.protocol_version.borrow().is_none());
        assert!(transport.is_connected());
    }

    #[test]
    fn test_with_config() {
        let config = HttpClientConfig {
            request_timeout: Duration::from_secs(60),
            sse_reconnect: false,
            ..Default::default()
        };
        let transport = HttpClientTransport::with_config("http://example.com", config);
        assert_eq!(transport.url, "http://example.com");
        assert_eq!(transport.config.request_timeout, Duration::from_secs(60));
        assert!(!transport.config.sse_reconnect);
    }

    #[test]
    fn test_with_client() {
        let client = reqwest::Client::new();
        let transport = HttpClientTransport::with_client("http://example.com", client);
        assert_eq!(transport.url, "http://example.com");
        assert!(transport.is_connected());
    }

    // =========================================================================
    // Auth builder tests
    // =========================================================================

    #[test]
    fn test_bearer_token() {
        let transport =
            HttpClientTransport::new("http://localhost:3000").bearer_token("sk-test-token");
        assert_eq!(
            transport.config.headers.get("Authorization").unwrap(),
            "Bearer sk-test-token"
        );
    }

    #[test]
    fn test_api_key() {
        let transport = HttpClientTransport::new("http://localhost:3000").api_key("sk-api-key-123");
        assert_eq!(
            transport.config.headers.get("Authorization").unwrap(),
            "Bearer sk-api-key-123"
        );
    }

    #[test]
    fn test_api_key_header() {
        let transport =
            HttpClientTransport::new("http://localhost:3000").api_key_header("X-API-Key", "my-key");
        assert_eq!(transport.config.headers.get("X-API-Key").unwrap(), "my-key");
        assert!(!transport.config.headers.contains_key("Authorization"));
    }

    #[test]
    fn test_basic_auth() {
        let transport =
            HttpClientTransport::new("http://localhost:3000").basic_auth("admin", "secret");
        let header = transport.config.headers.get("Authorization").unwrap();
        assert!(header.starts_with("Basic "));
        use base64::Engine;
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(header.strip_prefix("Basic ").unwrap())
            .unwrap();
        assert_eq!(String::from_utf8(decoded).unwrap(), "admin:secret");
    }

    #[test]
    fn test_custom_header() {
        let transport = HttpClientTransport::new("http://localhost:3000")
            .header("X-Custom", "value1")
            .header("X-Another", "value2");
        assert_eq!(transport.config.headers.get("X-Custom").unwrap(), "value1");
        assert_eq!(transport.config.headers.get("X-Another").unwrap(), "value2");
    }

    #[test]
    fn test_chaining_with_config() {
        let config = HttpClientConfig {
            request_timeout: Duration::from_secs(60),
            ..Default::default()
        };
        let transport =
            HttpClientTransport::with_config("http://localhost:3000", config).bearer_token("tk");
        assert_eq!(transport.config.request_timeout, Duration::from_secs(60));
        assert_eq!(
            transport.config.headers.get("Authorization").unwrap(),
            "Bearer tk"
        );
    }

    #[test]
    fn test_last_auth_wins() {
        let transport = HttpClientTransport::new("http://localhost:3000")
            .bearer_token("token1")
            .basic_auth("user", "pass");
        let header = transport.config.headers.get("Authorization").unwrap();
        assert!(header.starts_with("Basic "));
    }

    #[test]
    fn test_config_bearer_token() {
        let config = HttpClientConfig::default().bearer_token("tk-123");
        assert_eq!(
            config.headers.get("Authorization").unwrap(),
            "Bearer tk-123"
        );
    }

    #[test]
    fn test_config_header() {
        let config = HttpClientConfig::default().header("X-Foo", "bar");
        assert_eq!(config.headers.get("X-Foo").unwrap(), "bar");
    }

    #[test]
    fn test_config_api_key_header() {
        let config = HttpClientConfig::default().api_key_header("X-Key", "secret");
        assert_eq!(config.headers.get("X-Key").unwrap(), "secret");
    }

    #[test]
    fn test_config_basic_auth() {
        let config = HttpClientConfig::default().basic_auth("user", "pw");
        let header = config.headers.get("Authorization").unwrap();
        assert!(header.starts_with("Basic "));
    }

    #[test]
    fn sep_2243_encodes_only_unsafe_values() {
        assert_eq!(encode_header_value("us west 1"), "us west 1");
        assert_eq!(encode_header_value(""), "");
        assert_eq!(encode_header_value(" padded "), "=?base64?IHBhZGRlZCA=?=");
        assert_eq!(
            encode_header_value("Hello, 世界"),
            "=?base64?SGVsbG8sIOS4lueVjA==?="
        );
    }

    #[test]
    fn oauth_error_body_is_not_misclassified_as_jsonrpc() {
        assert!(!is_jsonrpc_error_response(&serde_json::json!({
            "error": "insufficient_scope",
            "error_description": "Token has insufficient scope"
        })));
        assert!(is_jsonrpc_error_response(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "error": {
                "code": -32022,
                "message": "Unsupported protocol version"
            }
        })));
    }

    #[test]
    fn event_stream_media_type_matches_only_the_complete_essence() {
        for content_type in [
            "text/event-stream",
            "Text/Event-Stream",
            "TEXT/EVENT-STREAM; charset=UTF-8",
            "text/event-stream ; charset=utf-8",
            " text/event-stream;",
        ] {
            assert!(is_event_stream_media_type(content_type), "{content_type}");
        }
        for content_type in [
            "",
            "text/event-streaming",
            "text/event-stream+json",
            "xtext/event-stream",
            "text/event-stream, application/json",
            "application/json, text/event-stream",
            "application/json; note=\"text/event-stream\"",
            "application/json; profile=text/event-stream",
        ] {
            assert!(!is_event_stream_media_type(content_type), "{content_type}");
        }
    }

    #[test]
    fn sep_2243_validates_custom_header_annotations() {
        let mappings = custom_header_mappings(&serde_json::json!({
            "type": "object",
            "properties": {
                "region": {"type": "string", "x-mcp-header": "Region"},
                "priority": {"type": "integer", "x-mcp-header": "Priority"},
                "enabled": {"type": ["boolean", "null"], "x-mcp-header": "Enabled"}
            }
        }))
        .unwrap();
        assert_eq!(mappings.len(), 3);

        for invalid in [
            // `number` is not an allowed header type (SEP-2243), alone or
            // combined with null.
            serde_json::json!({
                "type": "object",
                "properties": {"ratio": {"type": "number", "x-mcp-header": "Ratio"}}
            }),
            serde_json::json!({
                "type": "object",
                "properties": {"ratio": {"type": ["number", "null"], "x-mcp-header": "Ratio"}}
            }),
            serde_json::json!({
                "type": "object",
                "properties": {"value": {"type": "object", "x-mcp-header": "Value"}}
            }),
            serde_json::json!({
                "type": "object",
                "properties": {
                    "a": {"type": "string", "x-mcp-header": "Region"},
                    "b": {"type": "string", "x-mcp-header": "region"}
                }
            }),
            serde_json::json!({
                "type": "object",
                "properties": {"value": {"type": "string", "x-mcp-header": "Bad Header"}}
            }),
        ] {
            assert!(custom_header_mappings(&invalid).is_err());
        }
    }

    #[test]
    fn sep_2243_filters_invalid_tools_and_caches_valid_mappings() {
        let mut transport = HttpClientTransport::new("http://localhost:3000");
        transport.protocol_version.send_replace(Some(
            crate::protocol::PROTOCOL_VERSION_2026_07_28.to_string(),
        ));
        let normalized = transport.normalize_incoming_message(
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "tools": [
                        {
                            "name": "valid",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "region": {"type": "string", "x-mcp-header": "Region"}
                                }
                            }
                        },
                        {
                            "name": "invalid",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "value": {"type": "array", "x-mcp-header": "Value"}
                                }
                            }
                        },
                        {
                            "name": "number_typed",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "ratio": {"type": "number", "x-mcp-header": "Ratio"}
                                }
                            }
                        }
                    ]
                }
            })
            .to_string(),
        );
        let parsed: serde_json::Value = serde_json::from_str(&normalized).unwrap();
        assert_eq!(parsed["result"]["tools"].as_array().unwrap().len(), 1);
        assert!(transport.tool_header_mappings.contains_key("valid"));
        assert!(!transport.tool_header_mappings.contains_key("invalid"));
        assert!(!transport.tool_header_mappings.contains_key("number_typed"));
    }

    fn tenant_mapping() -> Vec<(String, Vec<String>)> {
        vec![("Tenant".to_string(), vec!["tenant".to_string()])]
    }

    fn mapped(schema: &serde_json::Value) -> Vec<(String, Vec<String>)> {
        custom_header_mappings(schema)
            .unwrap_or_else(|error| panic!("{error}: {schema}"))
            .into_iter()
            .map(|mapping| (mapping.suffix, mapping.property_path))
            .collect()
    }

    #[test]
    fn sep_2243_property_names_are_not_annotations() {
        assert!(
            mapped(&serde_json::json!({
                "type": "object",
                "properties": {"x-mcp-header": {"type": "string"}}
            }))
            .is_empty()
        );
        assert_eq!(
            mapped(&serde_json::json!({
                "type": "object",
                "properties": {
                    "x-mcp-header": {"type": "string"},
                    "tenant": {"type": "string", "x-mcp-header": "Tenant"}
                },
                "dependentRequired": {"x-mcp-header": ["tenant"]}
            })),
            tenant_mapping()
        );
        // Every property-name map, at the root and inside a subschema.
        for keyword in [
            "patternProperties",
            "$defs",
            "definitions",
            "dependentSchemas",
            "dependencies",
        ] {
            let name_map = serde_json::json!({"x-mcp-header": {"type": "string"}});
            assert!(
                mapped(&serde_json::json!({"type": "object", keyword: name_map})).is_empty(),
                "{keyword}"
            );
            assert!(
                mapped(&serde_json::json!({
                    "type": "object",
                    "allOf": [{keyword: name_map}]
                }))
                .is_empty(),
                "allOf/{keyword}"
            );
        }
        // A real annotation on a property that happens to have the name.
        assert_eq!(
            mapped(&serde_json::json!({
                "type": "object",
                "properties": {
                    "x-mcp-header": {"type": "string", "x-mcp-header": "Tenant"}
                }
            })),
            vec![("Tenant".to_string(), vec!["x-mcp-header".to_string()])]
        );
    }

    #[test]
    fn sep_2243_literal_data_is_not_an_annotation() {
        let literal = serde_json::json!({"x-mcp-header": "Tenant", "nested": {"x-mcp-header": 1}});
        for (keyword, value) in [
            ("const", literal.clone()),
            ("enum", serde_json::json!([literal])),
            ("default", literal.clone()),
            ("examples", serde_json::json!([literal])),
            (
                "dependentRequired",
                serde_json::json!({"x-mcp-header": ["tenant"]}),
            ),
        ] {
            assert_eq!(
                mapped(&serde_json::json!({
                    "type": "object",
                    keyword: value,
                    "properties": {
                        "tenant": {"type": "string", "x-mcp-header": "Tenant", keyword: value},
                        "other": {"type": "object", keyword: value}
                    }
                })),
                tenant_mapping(),
                "{keyword}"
            );
        }
    }

    #[test]
    fn sep_2243_rejects_annotations_off_the_properties_chain() {
        let annotated = serde_json::json!({"type": "string", "x-mcp-header": "Tenant"});
        let mut schemas = vec![
            // The root is not a property.
            serde_json::json!({"type": "string", "x-mcp-header": "Tenant"}),
        ];
        for keyword in [
            "additionalProperties",
            "propertyNames",
            "items",
            "additionalItems",
            "contains",
            "unevaluatedItems",
            "unevaluatedProperties",
            "not",
            "if",
            "then",
            "else",
            "contentSchema",
        ] {
            schemas.push(serde_json::json!({"type": "object", keyword: annotated}));
        }
        for keyword in ["allOf", "anyOf", "oneOf", "prefixItems", "items"] {
            schemas.push(serde_json::json!({"type": "object", keyword: [annotated]}));
        }
        for keyword in [
            "patternProperties",
            "$defs",
            "definitions",
            "dependentSchemas",
            "dependencies",
        ] {
            schemas.push(serde_json::json!({"type": "object", keyword: {"tenant": annotated}}));
        }
        // Off-chain below a real property, and a combinator nested in $defs.
        schemas.push(serde_json::json!({
            "type": "object",
            "properties": {"a": {"type": "object", "anyOf": [{"properties": {"b": annotated}}]}}
        }));
        schemas.push(serde_json::json!({
            "type": "object",
            "$defs": {"a": {"oneOf": [{"not": annotated}]}}
        }));
        // A sibling real mapping does not hide the off-chain one.
        schemas.push(serde_json::json!({
            "type": "object",
            "properties": {"tenant": annotated},
            "dependentSchemas": {"tenant": {"properties": {"other": annotated}}}
        }));
        for schema in schemas {
            assert!(
                custom_header_mappings(&schema).is_err_and(|error| error.contains("reachable")),
                "{schema}"
            );
        }
    }

    #[test]
    fn sep_2243_normalization_keeps_tool_with_annotation_lookalikes() {
        let mut transport = HttpClientTransport::new("http://localhost:3000");
        transport.protocol_version.send_replace(Some(
            crate::protocol::PROTOCOL_VERSION_2026_07_28.to_string(),
        ));
        let normalized = transport.normalize_incoming_message(
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "tools": [
                        {
                            "name": "lookalike",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "x-mcp-header": {"type": "string"},
                                    "tenant": {"type": "string", "x-mcp-header": "Tenant"}
                                },
                                "dependentRequired": {"x-mcp-header": ["tenant"]}
                            }
                        },
                        {
                            "name": "off_chain",
                            "inputSchema": {
                                "type": "object",
                                "dependentSchemas": {
                                    "a": {
                                        "properties": {
                                            "b": {"type": "string", "x-mcp-header": "B"}
                                        }
                                    }
                                }
                            }
                        }
                    ]
                }
            })
            .to_string(),
        );
        let parsed: serde_json::Value = serde_json::from_str(&normalized).unwrap();
        let tools = parsed["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["name"], "lookalike");
        let mappings = &transport.tool_header_mappings["lookalike"];
        assert_eq!(mappings.len(), 1);
        assert_eq!(mappings[0].suffix, "Tenant");
        assert_eq!(mappings[0].property_path, ["tenant"]);
        assert!(!transport.tool_header_mappings.contains_key("off_chain"));
    }

    fn tools_page(id: i64, tool: &str) -> String {
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "tools": [{
                    "name": tool,
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "region": {"type": "string", "x-mcp-header": "Region"}
                        }
                    }
                }]
            }
        })
        .to_string()
    }

    /// Only a first-page `tools/list` response replaces the mappings; a page
    /// requested with a cursor adds to them, and `tools/list_changed` drops
    /// them (#1589).
    #[test]
    fn tools_list_pages_merge_header_mappings_until_list_changed() {
        let mut transport = HttpClientTransport::new("http://localhost:3000");
        transport.protocol_version.send_replace(Some(
            crate::protocol::PROTOCOL_VERSION_2026_07_28.to_string(),
        ));

        transport
            .pending_tools_lists
            .push((serde_json::json!(1), false));
        transport.normalize_incoming_message(tools_page(1, "first"));
        transport
            .pending_tools_lists
            .push((serde_json::json!(2), true));
        transport.normalize_incoming_message(tools_page(2, "second"));
        assert!(transport.pending_tools_lists.is_empty());
        assert!(transport.tool_header_mappings.contains_key("first"));
        assert!(transport.tool_header_mappings.contains_key("second"));

        // A new first page replaces what was learned before.
        transport
            .pending_tools_lists
            .push((serde_json::json!(3), false));
        transport.normalize_incoming_message(tools_page(3, "third"));
        assert_eq!(transport.tool_header_mappings.len(), 1);
        assert!(transport.tool_header_mappings.contains_key("third"));

        transport
            .pending_tools_lists
            .push((serde_json::json!(4), true));
        transport.normalize_incoming_message(tools_page(4, "fourth"));
        assert_eq!(transport.tool_header_mappings.len(), 2);

        let notification = serde_json::json!({
            "jsonrpc": "2.0",
            "method": "notifications/tools/list_changed"
        })
        .to_string();
        assert_eq!(
            transport.normalize_incoming_message(notification.clone()),
            notification
        );
        assert!(transport.tool_header_mappings.is_empty());
    }

    /// An error response for a pending `tools/list` still consumes its entry.
    #[test]
    fn tools_list_error_response_clears_pending_entry() {
        let mut transport = HttpClientTransport::new("http://localhost:3000");
        transport.protocol_version.send_replace(Some(
            crate::protocol::PROTOCOL_VERSION_2026_07_28.to_string(),
        ));
        transport
            .pending_tools_lists
            .push((serde_json::json!(7), true));
        transport.normalize_incoming_message(
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 7,
                "error": {"code": -32603, "message": "boom"}
            })
            .to_string(),
        );
        assert!(transport.pending_tools_lists.is_empty());
    }

    // =========================================================================
    // Response vs. request classification (#1466)
    // =========================================================================

    /// A response (id present, no method) -- the client's reply to a
    /// server-initiated request -- must never be tracked in `request_tasks`,
    /// even when its id collides with one of the client's own request ids.
    /// A request with the same id is tracked as before, and `cancel_request`
    /// on that id only ever touches the client's own request.
    #[tokio::test]
    async fn responses_are_not_tracked_in_request_tasks() {
        let mut transport = HttpClientTransport::new("http://127.0.0.1:1");
        transport.session_id = Some("test-session".to_string());

        // The client's reply to a server request sharing id 7 with one of
        // the client's own (hypothetical) requests below.
        transport
            .send(r#"{"jsonrpc":"2.0","id":7,"result":{}}"#)
            .await
            .unwrap();
        assert!(
            transport.request_tasks.is_empty(),
            "a response must never be tracked in request_tasks"
        );

        // The client's own request using the same id is tracked normally.
        transport
            .send(r#"{"jsonrpc":"2.0","id":7,"method":"ping","params":{}}"#)
            .await
            .unwrap();
        assert!(
            transport.request_tasks.contains_key(&RequestId::Number(7)),
            "a request must still be tracked in request_tasks"
        );

        // cancel_request on the colliding id only ever aborts the client's
        // own request POST, never a reply (which was never inserted).
        transport
            .cancel_request(&RequestId::Number(7))
            .await
            .unwrap();
        assert!(transport.request_tasks.is_empty());
    }

    // =========================================================================
    // Redirect policy (#1475)
    // =========================================================================

    fn url(s: &str) -> reqwest::Url {
        reqwest::Url::parse(s).unwrap()
    }

    #[test]
    fn only_body_preserving_redirect_statuses_are_followed() {
        use reqwest::StatusCode;
        assert!(redirect_preserves_request(StatusCode::TEMPORARY_REDIRECT));
        assert!(redirect_preserves_request(StatusCode::PERMANENT_REDIRECT));
        for status in [
            StatusCode::MOVED_PERMANENTLY,
            StatusCode::FOUND,
            StatusCode::SEE_OTHER,
        ] {
            assert!(!redirect_preserves_request(status), "{status}");
        }
    }

    #[test]
    fn same_origin_redirect_is_followed_by_default() {
        assert!(should_follow_redirect(
            &url("https://example.com/mcp"),
            &url("https://example.com/other"),
            false,
        ));
    }

    #[test]
    fn different_port_is_not_same_origin_by_default() {
        assert!(!should_follow_redirect(
            &url("https://example.com:8443/mcp"),
            &url("https://example.com:9443/mcp"),
            false,
        ));
    }

    #[test]
    fn default_port_matches_an_explicit_default_port() {
        // `https` defaults to 443, so an explicit `:443` is the same origin
        // as one with the port omitted.
        assert!(should_follow_redirect(
            &url("https://example.com/mcp"),
            &url("https://example.com:443/other"),
            false,
        ));
    }

    #[test]
    fn cross_host_redirect_is_not_followed_by_default() {
        assert!(!should_follow_redirect(
            &url("https://example.com/mcp"),
            &url("https://attacker.example/mcp"),
            false,
        ));
    }

    #[test]
    fn cross_host_redirect_is_followed_when_opted_in() {
        assert!(should_follow_redirect(
            &url("https://example.com/mcp"),
            &url("https://attacker.example/mcp"),
            true,
        ));
    }

    #[test]
    fn https_to_http_downgrade_is_never_followed_even_when_opted_in() {
        assert!(!should_follow_redirect(
            &url("https://example.com/mcp"),
            &url("http://example.com/mcp"),
            false,
        ));
        assert!(!should_follow_redirect(
            &url("https://example.com/mcp"),
            &url("http://attacker.example/mcp"),
            true,
        ));
    }

    #[test]
    fn http_to_https_redirect_is_not_a_downgrade() {
        // Not a downgrade, but still a scheme change, so it needs the same
        // opt-in as any other cross-origin redirect.
        assert!(!should_follow_redirect(
            &url("http://example.com/mcp"),
            &url("https://example.com/mcp"),
            false,
        ));
        assert!(should_follow_redirect(
            &url("http://example.com/mcp"),
            &url("https://example.com/mcp"),
            true,
        ));
    }

    // =========================================================================
    // #1713: a failed background POST fails only its own request
    // =========================================================================

    mod request_failure_scope {
        use super::*;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::{TcpListener, TcpSocket, TcpStream};

        const WAIT: Duration = Duration::from_secs(5);
        const MODERN_META: &str =
            r#""_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28"}"#;

        /// How the server answers the one request it is told to fail.
        #[derive(Clone, Debug)]
        enum Failure {
            /// Read the request, then close the socket without a response
            /// byte: the keep-alive race, seen from the client.
            DropWithoutResponse,
            /// Send a 200 head promising more body than follows, then close.
            BodyCutShort,
            /// Read the request and hold the connection this long before
            /// closing it without a response: a slow reply.
            Hold(Duration),
            /// Answer with a `307` to this location.
            Redirect(String),
            /// Answer with this status and an empty body (#1730).
            Status(u16),
            /// Answer with this status and a JSON-RPC error body (#1730).
            StatusWithJsonRpc(u16),
            /// Answer with an SSE stream whose first event grows past any
            /// reasonable `max_sse_event_size` without ending (#1715). The
            /// cap applies to an unfinished event; one that ends within a
            /// single read is parsed whole.
            OversizedSseEvent,
            /// Answer with an SSE stream holding only an event id and a
            /// `retry:` hint, then end it: cleanly, or with the body cut
            /// short so the read fails (#1715).
            RetryThenEnd { cut: bool },
            /// Answer 404 with a JSON-RPC error body that is cut short, so
            /// the body read fails (#1715).
            NotFoundBodyCut,
        }

        /// A running fixture: its URL, every request head it read, and every
        /// error it hit writing a response. A test asserts `errors` is empty
        /// so a fixture that failed to write is not mistaken for the failure
        /// under test.
        struct Fixture {
            url: String,
            heads: Arc<std::sync::Mutex<Vec<String>>>,
            errors: Arc<std::sync::Mutex<Vec<String>>>,
        }

        impl Fixture {
            fn assert_wrote_everything(&self) {
                let errors = self.errors.lock().unwrap();
                assert!(errors.is_empty(), "fixture write errors: {errors:?}");
            }
        }

        /// Read one HTTP/1.1 request; return its head and body.
        pub(super) async fn read_request(stream: &mut TcpStream) -> Option<(String, String)> {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
                    let len = head
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    while buf.len() < end + 4 + len {
                        let n = stream.read(&mut chunk).await.ok()?;
                        if n == 0 {
                            return None;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    let body = String::from_utf8_lossy(&buf[end + 4..end + 4 + len]).into_owned();
                    return Some((head, body));
                }
                let n = stream.read(&mut chunk).await.ok()?;
                if n == 0 {
                    return None;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
        }

        async fn write_raw(stream: &mut TcpStream, bytes: &[u8]) -> std::io::Result<()> {
            stream.write_all(bytes).await?;
            stream.flush().await
        }

        fn json_response(extra: &str, body: &str) -> String {
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
        }

        /// A raw server that fails the request with id `fail_id` as `failure`
        /// describes, answers `initialize` with a 2025-11-25 session, and
        /// answers anything else with an empty result echoing the request's
        /// id. One connection per request.
        async fn serve(fail_id: i64, failure: Failure) -> Fixture {
            serve_on(
                TcpListener::bind("127.0.0.1:0").await.unwrap(),
                fail_id,
                failure,
            )
        }

        /// [`serve`] on a listener the test already holds.
        fn serve_on(listener: TcpListener, fail_id: i64, failure: Failure) -> Fixture {
            let url = format!("http://{}", listener.local_addr().unwrap());
            let heads = Arc::new(std::sync::Mutex::new(Vec::new()));
            let errors = Arc::new(std::sync::Mutex::new(Vec::new()));
            let (seen, errs) = (heads.clone(), errors.clone());
            tokio::spawn(async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    let (seen, errs, failure) = (seen.clone(), errs.clone(), failure.clone());
                    tokio::spawn(async move {
                        let Some((head, body)) = read_request(&mut stream).await else {
                            return;
                        };
                        seen.lock().unwrap().push(head);
                        let value: serde_json::Value = serde_json::from_str(&body).unwrap();
                        let id = value["id"].clone();
                        let written = if id == fail_id {
                            match failure {
                                Failure::DropWithoutResponse => Ok(()),
                                Failure::BodyCutShort => {
                                    write_raw(
                                        &mut stream,
                                        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 500\r\n\r\n{\"jsonrpc\"",
                                    )
                                    .await
                                }
                                Failure::Hold(duration) => {
                                    tokio::time::sleep(duration).await;
                                    Ok(())
                                }
                                Failure::Redirect(location) => {
                                    let response = format!(
                                        "HTTP/1.1 307 Temporary Redirect\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                                    );
                                    write_raw(&mut stream, response.as_bytes()).await
                                }
                                Failure::Status(code) => {
                                    let response = format!(
                                        "HTTP/1.1 {code} Status\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                                    );
                                    write_raw(&mut stream, response.as_bytes()).await
                                }
                                Failure::StatusWithJsonRpc(code) => {
                                    let body = format!(
                                        r#"{{"jsonrpc":"2.0","id":{id},"error":{{"code":-32603,"message":"upstream failed"}}}}"#
                                    );
                                    let response = format!(
                                        "HTTP/1.1 {code} Status\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                        body.len()
                                    );
                                    write_raw(&mut stream, response.as_bytes()).await
                                }
                                Failure::OversizedSseEvent => {
                                    let body = format!("data: {}\n", "x".repeat(4096));
                                    let response = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                        body.len()
                                    );
                                    write_raw(&mut stream, response.as_bytes()).await
                                }
                                Failure::RetryThenEnd { cut } => {
                                    let body = "id: e-1\nretry: 10\n\n";
                                    // A declared length past the bytes sent makes
                                    // the close a body read error.
                                    let declared = body.len() + if cut { 100 } else { 0 };
                                    let response = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {declared}\r\nConnection: close\r\n\r\n{body}"
                                    );
                                    write_raw(&mut stream, response.as_bytes()).await
                                }
                                Failure::NotFoundBodyCut => {
                                    let body = format!(
                                        r#"{{"jsonrpc":"2.0","id":{id},"error":{{"code":-32601,"message":"Method not found"}}}}"#
                                    );
                                    let response = format!(
                                        "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                        body.len() + 100,
                                        &body[..body.len() / 2]
                                    );
                                    write_raw(&mut stream, response.as_bytes()).await
                                }
                            }
                        } else if value["method"] == "initialize" {
                            let reply = format!(
                                r#"{{"jsonrpc":"2.0","id":{id},"result":{{"protocolVersion":"2025-11-25","capabilities":{{}},"serverInfo":{{"name":"raw","version":"0"}}}}}}"#
                            );
                            let response = json_response(
                                "mcp-session-id: s-1\r\nmcp-protocol-version: 2025-11-25\r\n",
                                &reply,
                            );
                            write_raw(&mut stream, response.as_bytes()).await
                        } else {
                            let reply = format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{{}}}}"#);
                            write_raw(&mut stream, json_response("", &reply).as_bytes()).await
                        };
                        if let Err(error) = written {
                            errs.lock().unwrap().push(format!("id {id}: {error}"));
                        }
                    });
                }
            });
            Fixture { url, heads, errors }
        }

        /// A loopback address nothing listens on yet, held for as long as
        /// the returned socket lives: it is bound, so no other process can
        /// take the port, but not listening until the test calls `listen`.
        /// How a connect to it fails depends on the platform: Linux refuses
        /// it, while macOS drops the SYN and the connect times out. Both are
        /// connect errors; see [`assert_connect_failure`].
        fn unreachable_address() -> (TcpSocket, std::net::SocketAddr) {
            let socket = TcpSocket::new_v4().unwrap();
            socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
            let address = socket.local_addr().unwrap();
            (socket, address)
        }

        fn config() -> HttpClientConfig {
            HttpClientConfig {
                auto_sse: false,
                request_timeout: WAIT,
                ..Default::default()
            }
        }

        /// A transport on a caller-supplied client with a short connect
        /// timeout, so a platform that drops the SYN to
        /// [`unreachable_address`] fails the connect quickly instead of at
        /// the request timeout. Its redirect policy is reqwest's default,
        /// which follows a `307` to any origin.
        fn connect_limited_transport(url: &str) -> HttpClientTransport {
            let client = reqwest::Client::builder()
                .connect_timeout(Duration::from_millis(500))
                .build()
                .unwrap();
            HttpClientTransport::with_client(url, client)
        }

        /// The messages `request_error_message` gives a reqwest error with
        /// `is_connect()`: refused, or timed out while connecting.
        const CONNECT_FAILURES: [&str; 2] = [
            "HTTP request failed: connection failed",
            "HTTP request failed: connection timed out",
        ];

        /// The request failed while connecting. Which connect failure is
        /// platform-dependent; that it is one is what decides `connected`.
        fn assert_connect_failure(message: &str) {
            assert!(
                CONNECT_FAILURES.contains(&message),
                "expected a connect failure, got: {message}"
            );
        }

        /// The request failed in the send itself, before any response head,
        /// on a connection that was made: the send-error branch, not a
        /// connect failure. The category after the prefix is left to the
        /// platform.
        fn assert_established_send_failure(message: &str) {
            assert!(
                message.starts_with("HTTP request failed: ")
                    && !CONNECT_FAILURES.contains(&message),
                "expected a send failure on an established connection, got: {message}"
            );
        }

        /// The response head arrived and reading the body failed: only the
        /// background path's body-read branch produces this prefix. The
        /// category after it (an I/O or a decode error) is left to the
        /// platform.
        fn assert_body_read_failure(message: &str) {
            assert!(
                message.starts_with("failed to read response body: HTTP request failed: "),
                "expected the body-read branch, got: {message}"
            );
        }

        fn transport(url: &str) -> HttpClientTransport {
            HttpClientTransport::with_config(url, config())
        }

        async fn next_frame(transport: &mut HttpClientTransport) -> serde_json::Value {
            let frame = tokio::time::timeout(WAIT, transport.recv())
                .await
                .expect("no frame arrived")
                .expect("recv failed")
                .expect("transport closed");
            serde_json::from_str(&frame).unwrap()
        }

        /// Wait for the background task of request `id` to finish, so any
        /// change it makes to `connected` has happened. Its error frame is
        /// sent before that change, so the frame alone does not prove it.
        async fn settle(transport: &mut HttpClientTransport, id: i64) {
            let task = transport
                .request_tasks
                .remove(&RequestId::Number(id))
                .expect("the request ran on a background task");
            tokio::time::timeout(WAIT, task)
                .await
                .expect("the background task did not finish")
                .unwrap();
        }

        fn modern_ping(id: i64) -> String {
            format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"ping","params":{{{MODERN_META}}}}}"#)
        }

        /// Send request `id`, return its error message once its task has
        /// settled, and check the message carries no URL.
        async fn failed_request(transport: &mut HttpClientTransport, id: i64, url: &str) -> String {
            transport.send(&modern_ping(id)).await.unwrap();
            let frame = next_frame(transport).await;
            assert_eq!(frame["id"], id, "{frame}");
            assert_eq!(frame["error"]["code"], -32000, "{frame}");
            let message = frame["error"]["message"].as_str().unwrap().to_string();
            assert!(!message.contains(url), "messages stay redacted: {message}");
            settle(transport, id).await;
            message
        }

        async fn assert_next_ping_succeeds(transport: &mut HttpClientTransport, id: i64) {
            transport.send(&modern_ping(id)).await.unwrap();
            let frame = next_frame(transport).await;
            assert_eq!(frame["id"], id, "{frame}");
            assert!(frame.get("result").is_some(), "got {frame}");
        }

        /// On a 2026-07-28 connection, one POST failing at the HTTP layer
        /// gets its error frame, leaves the transport connected, and the next
        /// request on the same transport succeeds. Each failure is pinned to
        /// its own branch by its message: the send-error branch for a
        /// dropped connection (the keep-alive race), the body-read branch for
        /// a cut-short body.
        #[tokio::test]
        async fn modern_request_failure_fails_only_that_request() {
            for failure in [Failure::DropWithoutResponse, Failure::BodyCutShort] {
                let fixture = serve(1, failure.clone()).await;
                let mut transport = transport(&fixture.url);

                let message = failed_request(&mut transport, 1, &fixture.url).await;
                match failure {
                    Failure::BodyCutShort => assert_body_read_failure(&message),
                    _ => assert_established_send_failure(&message),
                }
                assert!(
                    transport.is_connected(),
                    "{failure:?}: one failed POST must not close the transport"
                );
                assert_next_ping_succeeds(&mut transport, 2).await;
                fixture.assert_wrote_everything();
            }
        }

        /// An event over `max_sse_event_size` in a POST's SSE response fails
        /// that request with a correlated error and leaves the transport
        /// connected. It used to close the transport and leave the caller
        /// waiting (#1715).
        #[tokio::test]
        async fn oversized_post_sse_event_fails_only_that_request() {
            let fixture = serve(1, Failure::OversizedSseEvent).await;
            let mut transport = HttpClientTransport::with_config(
                &fixture.url,
                HttpClientConfig {
                    max_sse_event_size: 256,
                    ..config()
                },
            );

            let message = failed_request(&mut transport, 1, &fixture.url).await;
            assert!(message.contains("256"), "names the limit: {message}");
            assert!(transport.is_connected());
            assert_next_ping_succeeds(&mut transport, 2).await;
            fixture.assert_wrote_everything();
        }

        /// A 2025-11-25 POST stream that ends after a `retry:` hint and no
        /// data hands resumption to the GET listener. With `auto_sse: false`
        /// there is none, so the request fails instead of waiting forever,
        /// whether the stream closed cleanly or broke (#1715).
        #[tokio::test]
        async fn retry_hint_without_a_listener_fails_the_request() {
            for cut in [false, true] {
                let fixture = serve(2, Failure::RetryThenEnd { cut }).await;
                let mut transport = transport(&fixture.url);
                transport
                    .send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#)
                    .await
                    .unwrap();
                assert_eq!(next_frame(&mut transport).await["id"], 1);
                assert!(!transport.sse_listener_alive.load(Ordering::Acquire));

                transport
                    .send(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#)
                    .await
                    .unwrap();
                let frame = next_frame(&mut transport).await;
                assert_eq!(frame["id"], 2, "cut={cut}: {frame}");
                assert_eq!(
                    frame["error"]["message"], NO_LISTENER_TO_RESUME,
                    "cut={cut}: {frame}"
                );
                settle(&mut transport, 2).await;
                assert!(transport.is_connected(), "cut={cut}");

                transport
                    .send(r#"{"jsonrpc":"2.0","id":3,"method":"tools/list","params":{}}"#)
                    .await
                    .unwrap();
                let frame = next_frame(&mut transport).await;
                assert_eq!(frame["id"], 3);
                assert!(frame.get("result").is_some(), "cut={cut}: {frame}");
                fixture.assert_wrote_everything();
            }
        }

        /// A sessionless 404 whose body breaks mid-read gets a status-only
        /// error, but does not close the transport: the complete body might
        /// have been a JSON-RPC error that leaves it open (#1715).
        #[tokio::test]
        async fn unreadable_404_body_keeps_the_transport() {
            let fixture = serve(1, Failure::NotFoundBodyCut).await;
            let mut transport = transport(&fixture.url);

            transport.send(&modern_ping(1)).await.unwrap();
            let frame = next_frame(&mut transport).await;
            assert_eq!(frame["id"], 1, "{frame}");
            assert_eq!(frame["error"]["code"], -32000, "{frame}");
            assert_eq!(frame["error"]["data"]["httpStatus"], 404, "{frame}");
            settle(&mut transport, 1).await;
            assert!(transport.is_connected());
            assert_next_ping_succeeds(&mut transport, 2).await;
            fixture.assert_wrote_everything();
        }

        /// Send modern request `id` and return the transport's typed failure
        /// for it (#1730).
        async fn failure_of(transport: &mut HttpClientTransport, id: i64) -> RequestFailure {
            transport.send(&modern_ping(id)).await.unwrap();
            let event = tokio::time::timeout(WAIT, transport.recv_event())
                .await
                .expect("no event arrived")
                .expect("recv failed")
                .expect("transport closed");
            match event {
                TransportEvent::RequestFailed(failure) => {
                    assert_eq!(failure.id, serde_json::json!(id));
                    failure
                }
                TransportEvent::Message(message) => panic!("expected a failure, got {message}"),
            }
        }

        /// Only a failed connect is provably unsent (#1730).
        #[tokio::test]
        async fn a_failed_connect_is_not_sent() {
            let (_held, address) = unreachable_address();
            let url = format!("http://{address}");
            let mut transport = connect_limited_transport(&url);
            let failure = failure_of(&mut transport, 1).await;
            assert_eq!(failure.delivery, Delivery::NotSent);
            assert_eq!(failure.http_status, None);
        }

        /// A server that reads the request and then drops the connection, or
        /// cuts its reply short, may have run it. hyper already resends a
        /// request it never started on a reused connection, so a send failure
        /// that reaches the transport is not provably unsent (#1730).
        #[tokio::test]
        async fn a_connection_lost_after_connecting_is_unknown() {
            for failure in [Failure::DropWithoutResponse, Failure::BodyCutShort] {
                let fixture = serve(1, failure.clone()).await;
                let mut transport = transport(&fixture.url);
                let result = failure_of(&mut transport, 1).await;
                assert_eq!(result.delivery, Delivery::Unknown, "{failure:?}");
                fixture.assert_wrote_everything();
            }
        }

        /// A status-only error is rejected when the status says the request
        /// was not processed, and open otherwise (#1730).
        #[tokio::test]
        async fn status_only_errors_classify_by_status() {
            for (status, delivery) in [
                (400, Delivery::Rejected),
                (429, Delivery::Rejected),
                (501, Delivery::Rejected),
                (503, Delivery::Rejected),
                (500, Delivery::Unknown),
                (502, Delivery::Unknown),
                (504, Delivery::Unknown),
            ] {
                let fixture = serve(1, Failure::Status(status)).await;
                let mut transport = transport(&fixture.url);
                let failure = failure_of(&mut transport, 1).await;
                assert_eq!(failure.delivery, delivery, "HTTP {status}");
                assert_eq!(failure.http_status, Some(status));
                assert_eq!(failure.error.code, -32000);
                fixture.assert_wrote_everything();
            }
        }

        #[tokio::test]
        async fn inline_initialize_reports_the_status_and_delivery() {
            use crate::ProtocolSupport;
            use crate::client::McpClient;

            for (status, delivery, session_lost) in [
                (401, Delivery::Rejected, false),
                (404, Delivery::Rejected, true),
                (503, Delivery::Rejected, false),
                (502, Delivery::Unknown, false),
            ] {
                let fixture = serve(1, Failure::Status(status)).await;
                let client = McpClient::builder()
                    .protocol_support(ProtocolSupport::stable())
                    .connect_simple(transport(&fixture.url))
                    .await
                    .unwrap();

                let error = client.initialize("test-client", "1.0.0").await.unwrap_err();
                assert_eq!(error.delivery(), Some(delivery), "HTTP {status}");
                assert_eq!(error.http_status(), Some(status));
                assert_eq!(error.is_session_lost(), session_lost, "HTTP {status}");
                fixture.assert_wrote_everything();
            }
        }

        #[tokio::test]
        async fn inline_initialize_without_an_answer_stays_unknown() {
            use crate::client::McpClient;

            let fixture = serve(1, Failure::DropWithoutResponse).await;
            let client = McpClient::connect(transport(&fixture.url)).await.unwrap();

            let error = client.initialize("test-client", "1.0.0").await.unwrap_err();
            assert_eq!(error.delivery(), Some(Delivery::Unknown));
            assert_eq!(error.http_status(), None);
            assert!(error.is_session_lost());
            fixture.assert_wrote_everything();
        }

        /// A 502 or 504 with a JSON-RPC body keeps the server's error, with
        /// its outcome open; another status's JSON-RPC body is an ordinary
        /// server answer (#1730).
        #[tokio::test]
        async fn a_gateway_jsonrpc_body_keeps_its_error_with_an_open_outcome() {
            let fixture = serve(1, Failure::StatusWithJsonRpc(502)).await;
            let mut gateway = transport(&fixture.url);
            let failure = failure_of(&mut gateway, 1).await;
            assert_eq!(failure.delivery, Delivery::Unknown);
            assert_eq!(failure.http_status, Some(502));
            assert_eq!(failure.error.code, -32603);

            let fixture = serve(1, Failure::StatusWithJsonRpc(500)).await;
            let mut server = transport(&fixture.url);
            server.send(&modern_ping(1)).await.unwrap();
            match server.recv_event().await.unwrap().unwrap() {
                TransportEvent::Message(message) => assert!(message.contains("-32603")),
                TransportEvent::RequestFailed(failure) => {
                    panic!("expected the server's frame: {failure:?}")
                }
            }
        }

        /// `recv` still returns a failure as the frame it always did, so a
        /// direct caller sees no change (#1730).
        #[tokio::test]
        async fn recv_still_returns_a_failure_as_a_frame() {
            let fixture = serve(1, Failure::Status(503)).await;
            let mut transport = transport(&fixture.url);
            transport.send(&modern_ping(1)).await.unwrap();
            let frame = next_frame(&mut transport).await;
            assert_eq!(frame["id"], 1);
            assert_eq!(frame["error"]["code"], -32000);
            assert_eq!(frame["error"]["data"]["httpStatus"], 503);
        }

        /// Through the client, the delivery state reaches the caller's error,
        /// and a transient status is not session loss (#1730).
        #[tokio::test]
        async fn the_client_reports_delivery_on_the_callers_error() {
            for (failure, delivery, status) in [
                (Failure::Status(503), Delivery::Rejected, Some(503)),
                (Failure::Status(502), Delivery::Unknown, Some(502)),
                (Failure::DropWithoutResponse, Delivery::Unknown, None),
            ] {
                let fixture = serve(2, failure.clone()).await;
                let client = crate::client::McpClient::connect(transport(&fixture.url))
                    .await
                    .unwrap();
                client.initialize("t", "1.0.0").await.unwrap();
                let error = client.ping().await.unwrap_err();
                assert_eq!(error.delivery(), Some(delivery), "{failure:?}: {error}");
                assert_eq!(error.http_status(), status, "{failure:?}");
                assert!(!error.is_session_lost(), "{failure:?}");
            }
        }

        /// The session-bound (2025-11-25) lifecycle follows the same rule:
        /// the session lives in `Mcp-Session-Id`, not in the TCP connection
        /// the failed POST used, so the next request reuses the session and
        /// succeeds.
        #[tokio::test]
        async fn session_request_failure_fails_only_that_request() {
            let fixture = serve(2, Failure::DropWithoutResponse).await;
            let mut transport = transport(&fixture.url);

            transport
                .send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#)
                .await
                .unwrap();
            assert_eq!(next_frame(&mut transport).await["id"], 1);
            assert_eq!(transport.session_id.as_deref(), Some("s-1"));

            transport
                .send(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#)
                .await
                .unwrap();
            let frame = next_frame(&mut transport).await;
            assert_eq!(frame["id"], 2);
            assert_established_send_failure(frame["error"]["message"].as_str().unwrap());
            settle(&mut transport, 2).await;
            assert!(transport.is_connected());
            assert_eq!(transport.session_id.as_deref(), Some("s-1"));

            transport
                .send(r#"{"jsonrpc":"2.0","id":3,"method":"tools/list","params":{}}"#)
                .await
                .unwrap();
            let frame = next_frame(&mut transport).await;
            assert_eq!(frame["id"], 3);
            assert!(frame.get("result").is_some(), "got {frame}");
            let heads = fixture.heads.lock().unwrap();
            assert!(
                heads.last().unwrap().contains("mcp-session-id: s-1"),
                "the next request stays on the same session"
            );
            fixture.assert_wrote_everything();
        }

        /// A connect failure (nothing listening) fails that request with a
        /// connect message, which a consumer can act on, and leaves the
        /// transport connected: once the server is listening on the same
        /// address, the next request on the same transport succeeds.
        #[tokio::test]
        async fn connect_failure_fails_only_that_request() {
            let (held, address) = unreachable_address();
            let url = format!("http://{address}");
            let mut transport = connect_limited_transport(&url);

            let message = failed_request(&mut transport, 1, &url).await;
            assert_connect_failure(&message);
            assert!(
                transport.is_connected(),
                "a failed connect must not latch the transport disconnected"
            );

            let fixture = serve_on(held.listen(16).unwrap(), -1, Failure::DropWithoutResponse);
            assert_next_ping_succeeds(&mut transport, 2).await;
            fixture.assert_wrote_everything();
        }

        /// A connection that is made but whose reply is slower than the
        /// request timeout fails only that request.
        #[tokio::test]
        async fn slow_response_fails_only_that_request() {
            let fixture = serve(1, Failure::Hold(Duration::from_secs(3))).await;
            let mut transport = HttpClientTransport::with_config(
                &fixture.url,
                HttpClientConfig {
                    request_timeout: Duration::from_secs(1),
                    ..config()
                },
            );

            let message = failed_request(&mut transport, 1, &fixture.url).await;
            assert_eq!(message, "HTTP request failed: timeout");
            assert!(transport.is_connected());
            assert_next_ping_succeeds(&mut transport, 2).await;
            fixture.assert_wrote_everything();
        }

        /// A followed redirect to another origin that cannot be connected to
        /// fails that request, and the transport stays connected: the next
        /// request reaches the endpoint. The transport is on a
        /// caller-supplied client, whose redirect policy the transport cannot
        /// observe; the outcome must not depend on knowing where it failed.
        #[tokio::test]
        async fn connect_failure_at_a_redirect_target_fails_only_that_request() {
            let (_held, target) = unreachable_address();
            let fixture = serve(1, Failure::Redirect(format!("http://{target}/mcp"))).await;
            let mut transport = connect_limited_transport(&fixture.url);

            let message = failed_request(&mut transport, 1, &fixture.url).await;
            assert_connect_failure(&message);
            assert!(
                transport.is_connected(),
                "a refused redirect target must not close the endpoint's transport"
            );
            assert_next_ping_succeeds(&mut transport, 2).await;
            assert_eq!(fixture.heads.lock().unwrap().len(), 2);
            fixture.assert_wrote_everything();
        }
    }

    // =========================================================================
    // #1647: only a complete error body is decoded as JSON-RPC
    // =========================================================================

    mod truncated_error_body {
        use super::*;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::{TcpListener, TcpStream};

        const LIMIT: usize = MAX_ERROR_BODY_SIZE;
        const WAIT: Duration = Duration::from_secs(5);

        /// A JSON-RPC error carrying a sentinel message, so a test can tell
        /// the server's error from one the transport made up.
        fn error_json(id: &str, code: i64) -> String {
            format!(
                r#"{{"jsonrpc":"2.0","id":{id},"error":{{"code":{code},"message":"server sentinel"}}}}"#
            )
        }

        /// `json` followed by spaces up to `len` bytes: still valid JSON.
        fn padded_to(json: &str, len: usize) -> String {
            format!("{json}{}", " ".repeat(len - json.len()))
        }

        /// The issue's fixture: a valid matching-id error padded to exactly
        /// the limit, then garbage. The whole document is invalid; its
        /// limit-sized prefix parses.
        fn padded_then_garbage(id: &str, code: i64) -> Vec<u8> {
            let mut body = padded_to(&error_json(id, code), LIMIT).into_bytes();
            body.extend_from_slice(b"garbage that makes the document invalid");
            body
        }

        /// Read one HTTP/1.1 request and return its body.
        async fn read_request(stream: &mut TcpStream) -> Option<String> {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
                    let len = head
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    while buf.len() < end + 4 + len {
                        let n = stream.read(&mut chunk).await.ok()?;
                        if n == 0 {
                            return None;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    return Some(
                        String::from_utf8_lossy(&buf[end + 4..end + 4 + len]).into_owned(),
                    );
                }
                let n = stream.read(&mut chunk).await.ok()?;
                if n == 0 {
                    return None;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
        }

        /// A raw server that hands each request's body and its socket to
        /// `respond`, one connection per request, so a test controls every
        /// byte and every pause of the response.
        async fn serve<F, Fut>(respond: F) -> String
        where
            F: Fn(String, TcpStream) -> Fut + Send + Sync + 'static,
            Fut: std::future::Future<Output = ()> + Send + 'static,
        {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let respond = Arc::new(respond);
            tokio::spawn(async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    let respond = respond.clone();
                    tokio::spawn(async move {
                        if let Some(body) = read_request(&mut stream).await {
                            respond(body, stream).await;
                        }
                    });
                }
            });
            url
        }

        async fn write_head(stream: &mut TcpStream, status: &str, extra: &str) {
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{extra}Connection: close\r\n\r\n"
            );
            let _ = stream.write_all(head.as_bytes()).await;
        }

        /// A complete response with `Content-Length`.
        async fn write_sized(stream: &mut TcpStream, status: &str, extra: &str, body: &[u8]) {
            write_head(
                stream,
                status,
                &format!("{extra}Content-Length: {}\r\n", body.len()),
            )
            .await;
            let _ = stream.write_all(body).await;
            let _ = stream.flush().await;
        }

        async fn write_chunk(stream: &mut TcpStream, bytes: &[u8]) -> std::io::Result<()> {
            stream
                .write_all(format!("{:x}\r\n", bytes.len()).as_bytes())
                .await?;
            stream.write_all(bytes).await?;
            stream.write_all(b"\r\n").await?;
            stream.flush().await
        }

        /// A chunked response sending `chunks` with a pause between each, so
        /// the client sees them as separate reads, then the terminator.
        async fn write_chunked(stream: &mut TcpStream, status: &str, chunks: &[&[u8]]) {
            write_head(stream, status, "Transfer-Encoding: chunked\r\n").await;
            for chunk in chunks {
                let _ = write_chunk(stream, chunk).await;
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let _ = stream.write_all(b"0\r\n\r\n").await;
            let _ = stream.flush().await;
        }

        async fn error_response(url: &str) -> reqwest::Response {
            reqwest::Client::new()
                .post(url)
                .body("{}")
                .send()
                .await
                .unwrap()
        }

        async fn read_with(url: &str, limit: usize) -> ErrorBody {
            let response = error_response(url).await;
            tokio::time::timeout(WAIT, read_error_body_limited(response, limit))
                .await
                .expect("the error body reader must not wait on the body's tail")
        }

        fn assert_truncated_prefix(body: &ErrorBody, expected: &[u8]) {
            match body {
                ErrorBody::Truncated(prefix) => {
                    assert_eq!(prefix.len(), expected.len(), "prefix length");
                    assert!(prefix.as_slice() == expected, "prefix content");
                }
                other => panic!("expected a truncated prefix, got {other:?}"),
            }
            assert_eq!(body.jsonrpc_error(), None, "a prefix is never decoded");
        }

        #[tokio::test]
        async fn complete_error_within_the_limit_is_decoded() {
            let url = serve(|_, mut s| async move {
                write_sized(
                    &mut s,
                    "400 Bad Request",
                    "",
                    error_json("1", -32602).as_bytes(),
                )
                .await;
            })
            .await;

            let body = read_with(&url, LIMIT).await;
            assert_eq!(body, ErrorBody::Complete(error_json("1", -32602)));
            let error = body.jsonrpc_error().expect("a complete error is decoded");
            assert_eq!(error["error"]["message"], "server sentinel");
        }

        #[tokio::test]
        async fn complete_error_split_across_chunks_is_decoded() {
            let json = error_json("1", -32602);
            let bytes = json.as_bytes().to_vec();
            let url = serve(move |_, mut s| {
                let bytes = bytes.clone();
                async move {
                    let (a, rest) = bytes.split_at(1);
                    let (b, c) = rest.split_at(rest.len() / 2);
                    write_chunked(&mut s, "400 Bad Request", &[a, b, c]).await;
                }
            })
            .await;

            let body = read_with(&url, LIMIT).await;
            assert_eq!(body, ErrorBody::Complete(json));
            assert!(body.jsonrpc_error().is_some());
        }

        /// The issue's fixture with a declared length: the prefix parses,
        /// the document does not, so nothing is decoded.
        #[tokio::test]
        async fn padded_error_then_garbage_with_content_length_is_not_decoded() {
            let fixture = padded_then_garbage("1", -32005);
            let sent = fixture.clone();
            let url = serve(move |_, mut s| {
                let sent = sent.clone();
                async move { write_sized(&mut s, "400 Bad Request", "", &sent).await }
            })
            .await;

            let body = read_with(&url, LIMIT).await;
            assert!(
                serde_json::from_slice::<serde_json::Value>(&fixture[..LIMIT]).is_ok(),
                "test setup: the retained prefix must be valid JSON on its own"
            );
            assert_truncated_prefix(&body, &fixture[..LIMIT]);
        }

        /// The same fixture, chunked, with the chunk boundary placed before,
        /// at, and after the limit.
        #[tokio::test]
        async fn padded_error_then_garbage_is_not_decoded_at_any_chunk_boundary() {
            let fixture = padded_then_garbage("1", -32005);
            for split in [1, LIMIT / 2, LIMIT - 1, LIMIT, LIMIT + 1, fixture.len() - 1] {
                let sent = fixture.clone();
                let url = serve(move |_, mut s| {
                    let sent = sent.clone();
                    async move {
                        let (a, b) = sent.split_at(split);
                        write_chunked(&mut s, "400 Bad Request", &[a, b]).await;
                    }
                })
                .await;

                let body = read_with(&url, LIMIT).await;
                assert_truncated_prefix(&body, &fixture[..LIMIT]);
            }
        }

        /// A body exactly at the limit whose `Content-Length` says so is
        /// complete, and still decoded.
        #[tokio::test]
        async fn error_exactly_at_the_limit_with_content_length_is_decoded() {
            let exact = padded_to(&error_json("1", -32602), LIMIT);
            let sent = exact.clone();
            let url = serve(move |_, mut s| {
                let sent = sent.clone();
                async move { write_sized(&mut s, "400 Bad Request", "", sent.as_bytes()).await }
            })
            .await;

            let body = read_with(&url, LIMIT).await;
            assert_eq!(body, ErrorBody::Complete(exact));
            assert!(body.jsonrpc_error().is_some());
        }

        /// A body that reaches the limit with no declared length is a prefix
        /// as soon as the limit is reached. The reader must not wait for the
        /// end of the body, which this server never sends.
        #[tokio::test]
        async fn error_at_the_limit_without_a_length_does_not_wait_for_the_end() {
            let exact = padded_to(&error_json("1", -32005), LIMIT).into_bytes();
            let sent = exact.clone();
            let url = serve(move |_, mut s| {
                let sent = sent.clone();
                async move {
                    write_head(&mut s, "400 Bad Request", "Transfer-Encoding: chunked\r\n").await;
                    let _ = write_chunk(&mut s, &sent).await;
                    std::future::pending::<()>().await;
                }
            })
            .await;

            let body = read_with(&url, LIMIT).await;
            assert_truncated_prefix(&body, &exact);
        }

        /// A diagnostic stream that never ends must not hold the request.
        #[tokio::test]
        async fn nonterminating_diagnostic_stream_returns_promptly() {
            let url = serve(|_, mut s| async move {
                write_head(
                    &mut s,
                    "500 Internal Server Error",
                    "Transfer-Encoding: chunked\r\n",
                )
                .await;
                let chunk = [b'x'; 1000];
                while write_chunk(&mut s, &chunk).await.is_ok() {}
            })
            .await;

            let body = read_with(&url, LIMIT).await;
            assert_truncated_prefix(&body, &[b'x'; LIMIT]);
        }

        /// Small limits make the boundary arithmetic visible.
        #[tokio::test]
        async fn chunk_boundaries_around_a_small_limit() {
            // (chunks, expected)
            let cases: [(&[&[u8]], ErrorBody); 4] = [
                (&[b"abc", b"defg"], ErrorBody::Complete("abcdefg".into())),
                (&[b"abcdefghi"], ErrorBody::Truncated(b"abcdefgh".to_vec())),
                (
                    &[b"abcdefg", b"hi"],
                    ErrorBody::Truncated(b"abcdefgh".to_vec()),
                ),
                // Reaching the limit with no declared length is a prefix even
                // if the terminator would have followed.
                (
                    &[b"abcd", b"efgh"],
                    ErrorBody::Truncated(b"abcdefgh".to_vec()),
                ),
            ];
            for (chunks, expected) in cases {
                let chunks: Vec<Vec<u8>> = chunks.iter().map(|c| c.to_vec()).collect();
                let url = serve(move |_, mut s| {
                    let chunks = chunks.clone();
                    async move {
                        let refs: Vec<&[u8]> = chunks.iter().map(Vec::as_slice).collect();
                        write_chunked(&mut s, "400 Bad Request", &refs).await;
                    }
                })
                .await;
                assert_eq!(read_with(&url, 8).await, expected);
            }
        }

        /// A body cut short is a read failure, and a complete-looking JSON
        /// error inside it is not decoded.
        #[tokio::test]
        async fn body_read_failure_is_not_decoded() {
            let url = serve(|_, mut s| async move {
                let json = error_json("1", -32005);
                write_head(
                    &mut s,
                    "400 Bad Request",
                    &format!("Content-Length: {}\r\n", json.len() + 100),
                )
                .await;
                let _ = s.write_all(json.as_bytes()).await;
                let _ = s.flush().await;
                // Closing here leaves 100 declared bytes unsent.
            })
            .await;

            let body = read_with(&url, LIMIT).await;
            assert_eq!(body, ErrorBody::ReadFailed);
            assert_eq!(body.jsonrpc_error(), None);
        }

        // ---------------------------------------------------------------------
        // Both request paths, through the transport
        // ---------------------------------------------------------------------

        fn client_transport(url: &str) -> HttpClientTransport {
            HttpClientTransport::with_config(
                url,
                HttpClientConfig {
                    auto_sse: false,
                    request_timeout: WAIT,
                    ..Default::default()
                },
            )
        }

        async fn next_frame(transport: &mut HttpClientTransport) -> serde_json::Value {
            let frame = tokio::time::timeout(WAIT, transport.recv())
                .await
                .expect("no frame arrived")
                .expect("recv failed")
                .expect("transport closed");
            serde_json::from_str(&frame).unwrap()
        }

        /// On an established 2025-11-25 session (the background request
        /// path), answer `tools/list` with `status`, `extra` headers, and
        /// `body`, and return the frame the transport delivers for it.
        async fn session_path_frame(
            status: &'static str,
            extra: &'static str,
            body: Vec<u8>,
        ) -> serde_json::Value {
            let url = serve(move |request, mut s| {
                let body = body.clone();
                async move {
                    if request.contains("\"initialize\"") {
                        let reply = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-11-25","capabilities":{},"serverInfo":{"name":"raw","version":"0"}}}"#;
                        write_sized(
                            &mut s,
                            "200 OK",
                            "mcp-session-id: s-1\r\nmcp-protocol-version: 2025-11-25\r\n",
                            reply.as_bytes(),
                        )
                        .await;
                    } else {
                        write_sized(&mut s, status, extra, &body).await;
                    }
                }
            })
            .await;

            let mut transport = client_transport(&url);
            transport
                .send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#)
                .await
                .unwrap();
            assert_eq!(next_frame(&mut transport).await["id"], 1);
            assert!(transport.session_id.is_some(), "test setup: session");
            transport
                .send(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#)
                .await
                .unwrap();
            next_frame(&mut transport).await
        }

        /// The fixture on a session request must not become a -32005 (which
        /// the message loop treats as an expired session) or any other
        /// server error: the caller gets the status-only transport error.
        #[tokio::test]
        async fn session_path_does_not_decode_a_truncated_session_signal() {
            let frame =
                session_path_frame("400 Bad Request", "", padded_then_garbage("2", -32005)).await;

            assert_eq!(frame["id"], 2);
            assert_eq!(frame["error"]["code"], -32000, "got {frame}");
            assert_ne!(frame["error"]["message"], "server sentinel");
            assert_eq!(frame["error"]["data"]["httpStatus"], 400);
            assert!(!frame.to_string().contains("garbage"), "bodies are private");
        }

        /// A complete -32005 body is still the session signal.
        #[tokio::test]
        async fn session_path_still_decodes_a_complete_session_signal() {
            let frame = session_path_frame(
                "400 Bad Request",
                "",
                error_json("null", -32005).into_bytes(),
            )
            .await;

            assert_eq!(frame["error"]["code"], -32005);
            assert_eq!(frame["error"]["message"], "server sentinel");
        }

        /// A truncated body on a 401 keeps the status and the challenge.
        #[tokio::test]
        async fn session_path_truncated_401_keeps_status_and_challenge() {
            let frame = session_path_frame(
                "401 Unauthorized",
                "WWW-Authenticate: Bearer realm=\"mcp\"\r\n",
                padded_then_garbage("2", -32001),
            )
            .await;

            assert_eq!(frame["id"], 2);
            assert_eq!(frame["error"]["code"], -32000);
            assert_eq!(frame["error"]["data"]["httpStatus"], 401);
            assert_eq!(
                frame["error"]["data"]["wwwAuthenticate"],
                r#"Bearer realm="mcp""#
            );
        }

        /// A failed body read on a session request is a status-only error,
        /// even when the bytes that did arrive form a JSON-RPC error.
        #[tokio::test]
        async fn session_path_read_failure_is_status_only() {
            let url = serve(|request, mut s| async move {
                if request.contains("\"initialize\"") {
                    let reply = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-11-25","capabilities":{},"serverInfo":{"name":"raw","version":"0"}}}"#;
                    write_sized(
                        &mut s,
                        "200 OK",
                        "mcp-session-id: s-1\r\nmcp-protocol-version: 2025-11-25\r\n",
                        reply.as_bytes(),
                    )
                    .await;
                } else {
                    let json = error_json("2", -32005);
                    write_head(
                        &mut s,
                        "400 Bad Request",
                        &format!("Content-Length: {}\r\n", json.len() + 100),
                    )
                    .await;
                    let _ = s.write_all(json.as_bytes()).await;
                    let _ = s.flush().await;
                }
            })
            .await;

            let mut transport = client_transport(&url);
            transport
                .send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#)
                .await
                .unwrap();
            next_frame(&mut transport).await;
            transport
                .send(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#)
                .await
                .unwrap();
            let frame = next_frame(&mut transport).await;

            assert_eq!(frame["id"], 2);
            assert_eq!(frame["error"]["code"], -32000, "got {frame}");
            assert_eq!(frame["error"]["data"]["httpStatus"], 400);
        }

        const MODERN_META: &str =
            r#""params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28"}}"#;

        /// A 2026-07-28 request also takes the background path.
        #[tokio::test]
        async fn modern_request_path_decodes_only_a_complete_error() {
            for (body, decoded) in [
                (padded_then_garbage("7", -32602), false),
                (error_json("7", -32602).into_bytes(), true),
            ] {
                let url = serve(move |_, mut s| {
                    let body = body.clone();
                    async move { write_sized(&mut s, "400 Bad Request", "", &body).await }
                })
                .await;
                let mut transport = client_transport(&url);
                transport
                    .send(&format!(
                        r#"{{"jsonrpc":"2.0","id":7,"method":"ping",{MODERN_META}}}"#
                    ))
                    .await
                    .unwrap();
                let frame = next_frame(&mut transport).await;

                assert_eq!(frame["id"], 7);
                if decoded {
                    assert_eq!(frame["error"]["code"], -32602);
                    assert_eq!(frame["error"]["message"], "server sentinel");
                } else {
                    assert_eq!(frame["error"]["code"], -32000, "got {frame}");
                    assert_eq!(frame["error"]["data"]["httpStatus"], 400);
                }
            }
        }

        /// The synchronous path (a 2026-07-28 notification) queues a decoded
        /// error only from a complete body; otherwise `send` fails with the
        /// HTTP status.
        #[tokio::test]
        async fn synchronous_path_decodes_only_a_complete_error() {
            let notification =
                format!(r#"{{"jsonrpc":"2.0","method":"notifications/cancelled",{MODERN_META}}}"#);

            let url = serve(|_, mut s| async move {
                write_sized(
                    &mut s,
                    "400 Bad Request",
                    "",
                    &padded_then_garbage("null", -32005),
                )
                .await;
            })
            .await;
            let mut transport = client_transport(&url);
            let error = tokio::time::timeout(WAIT, transport.send(&notification))
                .await
                .expect("send hung")
                .expect_err("a truncated body must not be queued as a JSON-RPC error");
            let message = error.to_string();
            assert!(message.contains("400"), "got: {message}");
            assert!(!message.contains("sentinel") && !message.contains("garbage"));
            assert!(
                tokio::time::timeout(Duration::from_millis(100), transport.recv())
                    .await
                    .is_err(),
                "nothing may be queued for a truncated body"
            );

            let url = serve(|_, mut s| async move {
                write_sized(
                    &mut s,
                    "400 Bad Request",
                    "",
                    error_json("null", -32005).as_bytes(),
                )
                .await;
            })
            .await;
            let mut transport = client_transport(&url);
            transport.send(&notification).await.unwrap();
            let frame = next_frame(&mut transport).await;
            assert_eq!(frame["error"]["code"], -32005);
            assert_eq!(frame["error"]["message"], "server sentinel");
        }
    }

    const LEGACY_PROTOCOL_WAIT: Duration = Duration::from_secs(5);

    async fn legacy_protocol_server(
        body_version: Option<&'static str>,
        initialize_as_sse: bool,
        response_version: Option<&'static str>,
    ) -> (
        HttpClientTransport,
        mpsc::Receiver<Option<String>>,
        JoinHandle<()>,
    ) {
        use tokio::io::AsyncWriteExt;
        use tokio::net::TcpListener;

        let version = body_version.or(response_version).unwrap();
        let response_version_header = response_version
            .map(|version| format!("mcp-protocol-version: {version}\r\n"))
            .unwrap_or_default();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (observed_tx, observed_rx) = mpsc::channel(2);
        let server = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (head, body) = request_failure_scope::read_request(&mut stream)
                    .await
                    .unwrap();
                let protocol_header = head
                    .lines()
                    .find_map(|line| line.strip_prefix("mcp-protocol-version:"))
                    .map(|value| value.trim().to_owned());
                let (status, headers, response) = if head.starts_with("get ") {
                    observed_tx.send(protocol_header).await.unwrap();
                    ("405 Method Not Allowed", String::new(), String::new())
                } else if head.starts_with("delete ") {
                    observed_tx.send(protocol_header).await.unwrap();
                    ("202 Accepted", String::new(), String::new())
                } else {
                    let request: serde_json::Value = serde_json::from_str(&body).unwrap();
                    let method = request["method"].as_str().unwrap();
                    match method {
                        "initialize" => {
                            let mut result = serde_json::json!({
                                "jsonrpc": "2.0",
                                "id": request["id"],
                                "result": {
                                    "capabilities": {"tools": {}},
                                    "serverInfo": {"name": "raw", "version": "0"}
                                }
                            });
                            if let Some(version) = body_version {
                                result["result"]["protocolVersion"] = serde_json::json!(version);
                            }
                            let (content_type, response) = if initialize_as_sse {
                                ("text/event-stream", format!("data: {result}\n\n"))
                            } else {
                                ("application/json", result.to_string())
                            };
                            let headers = format!(
                                "Content-Type: {content_type}\r\nmcp-session-id: s-1\r\n{response_version_header}"
                            );
                            ("200 OK", headers, response)
                        }
                        _ if protocol_header.as_deref() != Some(version) => {
                            ("400 Bad Request", String::new(), String::new())
                        }
                        "notifications/initialized" => (
                            "202 Accepted",
                            response_version_header.clone(),
                            String::new(),
                        ),
                        "tools/list" => (
                            "200 OK",
                            "Content-Type: application/json\r\n".to_owned(),
                            serde_json::json!({
                                "jsonrpc": "2.0",
                                "id": request["id"],
                                "result": {"tools": []}
                            })
                            .to_string(),
                        ),
                        _ => panic!("unexpected request: {request}"),
                    }
                };
                let raw = format!(
                    "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{response}",
                    response.len()
                );
                stream.write_all(raw.as_bytes()).await.unwrap();
            }
        });

        let transport = HttpClientTransport::with_config(
            url,
            HttpClientConfig {
                request_timeout: LEGACY_PROTOCOL_WAIT,
                ..Default::default()
            },
        );
        (transport, observed_rx, server)
    }

    async fn assert_legacy_protocol_header(
        version: &'static str,
        initialize_as_sse: bool,
        response_version: Option<&'static str>,
    ) {
        let (transport, mut observed_rx, server) =
            legacy_protocol_server(Some(version), initialize_as_sse, response_version).await;
        let client = crate::client::McpClient::connect(transport).await.unwrap();
        let result = client.initialize("raw-client", "1.0.0").await.unwrap();
        assert_eq!(result.protocol_version, version);
        assert!(client.list_tools().await.unwrap().tools.is_empty());
        let first_get = tokio::time::timeout(LEGACY_PROTOCOL_WAIT, observed_rx.recv())
            .await
            .unwrap()
            .unwrap();
        if initialize_as_sse {
            assert!(
                first_get.as_deref() == response_version || first_get.as_deref() == Some(version),
                "the initial SSE GET uses the version available at startup: {first_get:?}"
            );
        } else {
            assert_eq!(
                first_get.as_deref(),
                Some(version),
                "the initial SSE GET uses the version from the buffered reply"
            );
        }
        client.shutdown().await.unwrap();
        assert_eq!(
            tokio::time::timeout(LEGACY_PROTOCOL_WAIT, observed_rx.recv())
                .await
                .unwrap(),
            Some(Some(version.to_owned())),
            "the session DELETE uses the negotiated version"
        );
        assert_eq!(
            observed_rx.try_recv(),
            Err(mpsc::error::TryRecvError::Empty),
            "only one listener GET was sent"
        );
        server.abort();
    }

    #[tokio::test]
    async fn legacy_posts_use_initialize_version_without_response_header() {
        assert_legacy_protocol_header(crate::protocol::LATEST_PROTOCOL_VERSION, false, None).await;
    }

    #[tokio::test]
    async fn legacy_posts_use_sse_initialize_downgrade_over_response_header() {
        assert_legacy_protocol_header(
            "2025-06-18",
            true,
            Some(crate::protocol::LATEST_PROTOCOL_VERSION),
        )
        .await;
    }

    #[tokio::test]
    async fn legacy_response_header_supplies_version_when_initialize_body_omits_it() {
        let version = "2025-06-18";
        let (mut transport, mut observed_rx, server) =
            legacy_protocol_server(None, false, Some(version)).await;
        transport
            .send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#)
            .await
            .unwrap();
        assert!(transport.initialize_reply_seen);
        let frame = tokio::time::timeout(LEGACY_PROTOCOL_WAIT, transport.recv())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let reply: serde_json::Value = serde_json::from_str(&frame).unwrap();
        assert!(reply["result"].get("protocolVersion").is_none());
        assert!(!transport.initialize_version_negotiated);
        assert_eq!(
            transport.protocol_version.borrow().as_deref(),
            Some(version)
        );
        transport
            .send(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
            .await
            .unwrap();
        assert_eq!(
            tokio::time::timeout(LEGACY_PROTOCOL_WAIT, observed_rx.recv())
                .await
                .unwrap(),
            Some(Some(version.to_owned())),
            "the initial SSE GET uses the response header"
        );
        transport.close().await.unwrap();
        assert_eq!(
            tokio::time::timeout(LEGACY_PROTOCOL_WAIT, observed_rx.recv())
                .await
                .unwrap(),
            Some(Some(version.to_owned())),
            "the session DELETE uses the response header"
        );
        assert_eq!(
            observed_rx.try_recv(),
            Err(mpsc::error::TryRecvError::Empty),
            "only one listener GET was sent"
        );
        server.abort();
    }

    #[tokio::test]
    async fn initialize_version_is_cleared_and_renegotiated_after_reset() {
        let mut transport = HttpClientTransport::new("http://localhost");
        transport.initialize_request_id = Some(RequestId::Number(1));
        transport
            .protocol_version
            .send_replace(Some("2025-06-18".to_owned()));

        for frame in [
            r#"{"jsonrpc":"2.0","id":2,"result":{"protocolVersion":"2025-11-25"}}"#,
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
        ] {
            transport.normalize_incoming_message(frame.to_owned());
            assert_eq!(
                transport.protocol_version.borrow().as_deref(),
                Some("2025-06-18")
            );
            assert!(!transport.initialize_reply_seen);
            assert!(!transport.initialize_version_negotiated);
        }

        let listener_version = transport.protocol_version.subscribe();
        transport.normalize_incoming_message(
            r#"{"jsonrpc":"2.0","id":"1","result":{"protocolVersion":"2025-11-25"}}"#.to_owned(),
        );
        assert_eq!(
            transport.protocol_version.borrow().as_deref(),
            Some("2025-11-25")
        );
        assert_eq!(listener_version.borrow().as_deref(), Some("2025-11-25"));
        assert!(transport.initialize_reply_seen);
        assert!(transport.initialize_version_negotiated);

        transport.reset_session().await;
        assert!(transport.protocol_version.borrow().is_none());
        assert!(transport.initialize_request_id.is_none());
        assert!(!transport.initialize_reply_seen);
        assert!(!transport.initialize_version_negotiated);

        transport.initialize_request_id = Some(RequestId::Number(2));
        transport.normalize_incoming_message(
            r#"{"jsonrpc":"2.0","id":2,"result":{"protocolVersion":"2025-06-18"}}"#.to_owned(),
        );
        assert_eq!(
            transport.protocol_version.borrow().as_deref(),
            Some("2025-06-18")
        );
        assert!(transport.initialize_version_negotiated);
    }

    #[test]
    fn initialize_reply_without_supported_version_is_terminal() {
        for frame in [
            r#"{"jsonrpc":"2.0","id":1,"result":{}}"#,
            r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":20251125}}"#,
            r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2026-07-28"}}"#,
            r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"1999-01-01"}}"#,
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32603,"message":"failed"}}"#,
        ] {
            let mut transport = HttpClientTransport::new("http://localhost");
            transport.initialize_request_id = Some(RequestId::Number(1));
            transport
                .protocol_version
                .send_replace(Some("2025-06-18".to_owned()));
            transport.normalize_incoming_message(frame.to_owned());
            assert!(transport.initialize_reply_seen, "{frame}");
            assert!(!transport.initialize_version_negotiated, "{frame}");
            assert_eq!(
                transport.protocol_version.borrow().as_deref(),
                Some("2025-06-18"),
                "{frame}"
            );

            transport.normalize_incoming_message(
                r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-11-25"}}"#.to_owned(),
            );
            assert_eq!(
                transport.protocol_version.borrow().as_deref(),
                Some("2025-06-18"),
                "{frame}"
            );
            assert!(!transport.initialize_version_negotiated, "{frame}");
        }
    }

    #[tokio::test]
    async fn sending_another_initialize_resets_reply_tracking() {
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut transport = HttpClientTransport::with_client("http://127.0.0.1:1", client);
        transport.config.request_timeout = Duration::from_secs(1);
        transport.initialize_request_id = Some(RequestId::Number(1));
        transport.initialize_reply_seen = true;
        transport.initialize_version_negotiated = true;

        let _ = transport
            .send(r#"{"jsonrpc":"2.0","id":2,"method":"initialize","params":{}}"#)
            .await;

        assert_eq!(transport.initialize_request_id, Some(RequestId::Number(2)));
        assert!(!transport.initialize_reply_seen);
        assert!(!transport.initialize_version_negotiated);
    }

    // =========================================================================
    // #1653: SSE text survives a code point split across network chunks
    // =========================================================================

    mod sse_chunk_boundaries {
        use super::*;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::{TcpListener, TcpStream};

        const WAIT: Duration = Duration::from_secs(5);

        /// A 2-byte, two 3-byte (CJK), and a 4-byte (emoji) character.
        const TEXT: &str = "caf\u{e9} \u{6f22}\u{5b57} \u{1f600}";

        /// Read one HTTP/1.1 request and return its request line and body.
        async fn read_request(stream: &mut TcpStream) -> Option<(String, String)> {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
                    let len = head
                        .to_ascii_lowercase()
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    while buf.len() < end + 4 + len {
                        let n = stream.read(&mut chunk).await.ok()?;
                        if n == 0 {
                            return None;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    let request_line = head.lines().next().unwrap_or_default().to_string();
                    let body = String::from_utf8_lossy(&buf[end + 4..end + 4 + len]).into_owned();
                    return Some((request_line, body));
                }
                let n = stream.read(&mut chunk).await.ok()?;
                if n == 0 {
                    return None;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
        }

        /// A raw server that hands each request's line, body, and socket to
        /// `respond`, so a test controls every byte and every pause.
        async fn serve<F, Fut>(respond: F) -> String
        where
            F: Fn(String, String, TcpStream) -> Fut + Send + Sync + 'static,
            Fut: std::future::Future<Output = ()> + Send + 'static,
        {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let respond = Arc::new(respond);
            tokio::spawn(async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    let respond = respond.clone();
                    tokio::spawn(async move {
                        if let Some((line, body)) = read_request(&mut stream).await {
                            respond(line, body, stream).await;
                        }
                    });
                }
            });
            url
        }

        /// Split `bytes` into chunks so that every multibyte character is cut
        /// `offset` bytes in (capped to stay inside the character).
        fn split_inside_each_char(
            text: &str,
            prefix: &str,
            suffix: &str,
            offset: usize,
        ) -> Vec<Vec<u8>> {
            let mut cuts = Vec::new();
            for (index, ch) in text.char_indices() {
                if ch.len_utf8() > 1 {
                    cuts.push(prefix.len() + index + offset.min(ch.len_utf8() - 1));
                }
            }
            let whole = format!("{prefix}{text}{suffix}").into_bytes();
            let mut chunks = Vec::new();
            let mut start = 0;
            for cut in cuts {
                chunks.push(whole[start..cut].to_vec());
                start = cut;
            }
            chunks.push(whole[start..].to_vec());
            chunks
        }

        /// Write an SSE response head and `chunks` as separate HTTP chunks
        /// with a pause between each, so the client reads them separately.
        /// With `finish`, the chunked body is then terminated.
        async fn write_sse(stream: &mut TcpStream, extra: &str, chunks: &[Vec<u8>], finish: bool) {
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n{extra}Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.write_all(head.as_bytes()).await;
            let _ = stream.flush().await;
            for chunk in chunks {
                let _ = stream
                    .write_all(format!("{:x}\r\n", chunk.len()).as_bytes())
                    .await;
                let _ = stream.write_all(chunk).await;
                let _ = stream.write_all(b"\r\n").await;
                let _ = stream.flush().await;
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            if finish {
                let _ = stream.write_all(b"0\r\n\r\n").await;
                let _ = stream.flush().await;
            }
        }

        async fn next_frame(transport: &mut HttpClientTransport) -> serde_json::Value {
            let frame = tokio::time::timeout(WAIT, transport.recv())
                .await
                .expect("no frame arrived")
                .expect("recv failed")
                .expect("transport closed");
            serde_json::from_str(&frame).unwrap()
        }

        /// POST path: the `initialize` reply arrives as an SSE stream whose
        /// chunks cut through every multibyte character.
        #[tokio::test]
        async fn post_sse_reply_decodes_split_code_points() {
            for offset in 1..=3 {
                let prefix = r#"data: {"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-11-25","capabilities":{},"serverInfo":{"name":"raw","version":"0"},"instructions":""#;
                let chunks = split_inside_each_char(TEXT, prefix, "\"}}\n\n", offset);
                assert!(chunks.len() > 4, "test setup: the stream is split");
                let url = serve(move |_, _, mut s| {
                    let chunks = chunks.clone();
                    async move { write_sse(&mut s, "", &chunks, true).await }
                })
                .await;

                let mut transport = HttpClientTransport::with_config(
                    &url,
                    HttpClientConfig {
                        auto_sse: false,
                        request_timeout: WAIT,
                        ..Default::default()
                    },
                );
                transport
                    .send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#)
                    .await
                    .unwrap();
                let frame = next_frame(&mut transport).await;

                assert_eq!(frame["id"], 1, "offset {offset}: got {frame}");
                assert_eq!(
                    frame["result"]["instructions"], TEXT,
                    "offset {offset}: got {frame}"
                );
                assert!(!frame.to_string().contains('\u{fffd}'));
            }
        }

        /// GET path: after `initialize` opens a session, the background
        /// stream delivers a notification whose chunks cut through every
        /// multibyte character.
        #[tokio::test]
        async fn get_stream_decodes_split_code_points() {
            for offset in 1..=3 {
                let prefix = r#"data: {"jsonrpc":"2.0","method":"notifications/message","params":{"level":"info","data":""#;
                let chunks = split_inside_each_char(TEXT, prefix, "\"}}\n\n", offset);
                let url = serve(move |line, _, mut s| {
                    let chunks = chunks.clone();
                    async move {
                        if line.starts_with("GET ") {
                            // Hold the stream open so the client does not
                            // reconnect and replay the event.
                            write_sse(&mut s, "", &chunks, false).await;
                            tokio::time::sleep(WAIT).await;
                        } else {
                            let reply = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-11-25","capabilities":{},"serverInfo":{"name":"raw","version":"0"}}}"#;
                            let head = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nmcp-session-id: s-1\r\nmcp-protocol-version: 2025-11-25\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                reply.len()
                            );
                            let _ = s.write_all(head.as_bytes()).await;
                            let _ = s.write_all(reply.as_bytes()).await;
                            let _ = s.flush().await;
                        }
                    }
                })
                .await;

                let mut transport = HttpClientTransport::with_config(
                    &url,
                    HttpClientConfig {
                        auto_sse: true,
                        sse_reconnect: false,
                        request_timeout: WAIT,
                        ..Default::default()
                    },
                );
                transport
                    .send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#)
                    .await
                    .unwrap();

                let mut notification = None;
                for _ in 0..2 {
                    let frame = next_frame(&mut transport).await;
                    if frame["method"] == "notifications/message" {
                        notification = Some(frame);
                        break;
                    }
                }
                let frame = notification.expect("the GET stream delivered no notification");

                assert_eq!(
                    frame["params"]["data"], TEXT,
                    "offset {offset}: got {frame}"
                );
                assert!(!frame.to_string().contains('\u{fffd}'));
            }
        }
    }

    // =========================================================================
    // #1806: the next GET resumes from the cursor the stream left behind
    // =========================================================================

    mod sse_resume_cursor {
        use super::*;
        use std::sync::atomic::AtomicUsize;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::{TcpListener, TcpStream};
        use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

        const WAIT: Duration = Duration::from_secs(5);

        const NOTE: &str = r#"{"jsonrpc":"2.0","method":"notifications/message","params":{"level":"info","data":"x"}}"#;
        const REPLY: &str = r#"{"jsonrpc":"2.0","id":2,"result":{}}"#;

        /// What follows `id: old` plus one notification, and the
        /// `Last-Event-ID` the next GET must then carry.
        struct Case {
            name: &'static str,
            after_old: String,
            /// Whether the stream ends on a block boundary. A POST stream
            /// that does is completed with the request's reply.
            terminated: bool,
            expected: Option<&'static str>,
        }

        fn cases() -> Vec<Case> {
            let case = |name, after_old: String, expected| Case {
                name,
                after_old,
                terminated: true,
                expected,
            };
            vec![
                case("no further ID", String::new(), Some("old")),
                case("id: alone", "id:\n\n".into(), None),
                case("id: and a space, alone", "id: \n\n".into(), None),
                case("bare id alone", "id\n\n".into(), None),
                case("id: with data", format!("id:\ndata: {NOTE}\n\n"), None),
                case("bare id with data", format!("id\ndata: {NOTE}\n\n"), None),
                case(
                    "a real ID after a clear",
                    format!("id:\n\nid: new\ndata: {NOTE}\n\n"),
                    Some("new"),
                ),
                Case {
                    name: "cut one newline before the clear takes effect",
                    after_old: "id:\n".into(),
                    terminated: false,
                    expected: Some("old"),
                },
                case("an ID-only block sets", "id: only\n\n".into(), Some("only")),
            ]
        }

        /// The stream of a case, and how many notifications it carries.
        fn stream_of(case: &Case, reply: bool) -> (Vec<u8>, usize) {
            let mut stream = format!("id: old\ndata: {NOTE}\n\n{}", case.after_old);
            let notes = stream.matches("data: ").count();
            if reply && case.terminated {
                stream.push_str(&format!("data: {REPLY}\n\n"));
            }
            (stream.into_bytes(), notes)
        }

        /// The stream whole, and in three-byte chunks.
        fn chunkings(stream: &[u8]) -> [Vec<Vec<u8>>; 2] {
            [
                vec![stream.to_vec()],
                stream.chunks(3).map(<[u8]>::to_vec).collect(),
            ]
        }

        /// Read one HTTP/1.1 request and return its head and body.
        async fn read_request(stream: &mut TcpStream) -> Option<(String, String)> {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
                    let len = head
                        .to_ascii_lowercase()
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    while buf.len() < end + 4 + len {
                        let n = stream.read(&mut chunk).await.ok()?;
                        if n == 0 {
                            return None;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    let body = String::from_utf8_lossy(&buf[end + 4..end + 4 + len]).into_owned();
                    return Some((head, body));
                }
                let n = stream.read(&mut chunk).await.ok()?;
                if n == 0 {
                    return None;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
        }

        /// The value of the request's `Last-Event-ID` header, if it has one.
        fn last_event_id(head: &str) -> Option<String> {
            head.lines().skip(1).find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("last-event-id")
                    .then(|| value.trim().to_string())
            })
        }

        async fn write_sse_head(stream: &mut TcpStream) {
            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(head.as_bytes()).await;
            let _ = stream.flush().await;
        }

        /// Write `chunks` as separate HTTP chunks with a pause between each,
        /// then end the body.
        async fn write_sse_body(stream: &mut TcpStream, chunks: &[Vec<u8>]) {
            for chunk in chunks {
                let _ = stream
                    .write_all(format!("{:x}\r\n", chunk.len()).as_bytes())
                    .await;
                let _ = stream.write_all(chunk).await;
                let _ = stream.write_all(b"\r\n").await;
                let _ = stream.flush().await;
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            let _ = stream.write_all(b"0\r\n\r\n").await;
            let _ = stream.flush().await;
        }

        struct Server {
            url: String,
            /// The `Last-Event-ID` of each GET, in arrival order.
            gets: UnboundedReceiver<Option<String>>,
            /// Lets the first GET stream send its body and end.
            release: Arc<Notify>,
        }

        impl Server {
            async fn next_get(&mut self) -> Option<String> {
                tokio::time::timeout(WAIT, self.gets.recv())
                    .await
                    .expect("no GET arrived")
                    .expect("server stopped")
            }
        }

        /// A raw session server. `initialize` is answered with JSON and a
        /// session ID. The first GET waits for `release`, sends
        /// `get_chunks` and ends, so the client reconnects; later GETs are
        /// held open. Request 2 is answered with `post_chunks` as SSE.
        async fn serve(get_chunks: Vec<Vec<u8>>, post_chunks: Vec<Vec<u8>>) -> Server {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let (gets_tx, gets) = unbounded_channel();
            let release = Arc::new(Notify::new());
            let get_count = Arc::new(AtomicUsize::new(0));
            let get_chunks = Arc::new(get_chunks);
            let post_chunks = Arc::new(post_chunks);
            let released = release.clone();
            tokio::spawn(async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    let gets_tx = gets_tx.clone();
                    let release = released.clone();
                    let get_count = get_count.clone();
                    let get_chunks = get_chunks.clone();
                    let post_chunks = post_chunks.clone();
                    tokio::spawn(async move {
                        let Some((head, body)) = read_request(&mut stream).await else {
                            return;
                        };
                        if head.starts_with("GET ") {
                            let _ = gets_tx.send(last_event_id(&head));
                            write_sse_head(&mut stream).await;
                            if get_count.fetch_add(1, Ordering::SeqCst) == 0 {
                                release.notified().await;
                                write_sse_body(&mut stream, &get_chunks).await;
                            } else {
                                tokio::time::sleep(WAIT).await;
                            }
                        } else if body.contains(r#""initialize""#) {
                            let reply = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-11-25","capabilities":{},"serverInfo":{"name":"raw","version":"0"}}}"#;
                            let head = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nmcp-session-id: s-1\r\nmcp-protocol-version: 2025-11-25\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                reply.len()
                            );
                            let _ = stream.write_all(head.as_bytes()).await;
                            let _ = stream.write_all(reply.as_bytes()).await;
                            let _ = stream.flush().await;
                        } else if body.contains(r#""id":2"#) {
                            write_sse_head(&mut stream).await;
                            write_sse_body(&mut stream, &post_chunks).await;
                        } else {
                            let _ = stream
                                .write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                                .await;
                            let _ = stream.flush().await;
                        }
                    });
                }
            });
            Server { url, gets, release }
        }

        async fn next_frame(transport: &mut HttpClientTransport) -> serde_json::Value {
            let frame = tokio::time::timeout(WAIT, transport.recv())
                .await
                .expect("no frame arrived")
                .expect("recv failed")
                .expect("transport closed");
            serde_json::from_str(&frame).unwrap()
        }

        /// Open a session and wait for its listener's first GET, which has
        /// no cursor to send.
        async fn connect(server: &mut Server) -> HttpClientTransport {
            connect_with_limit(server, DEFAULT_MAX_SSE_EVENT_SIZE).await
        }

        async fn connect_with_limit(
            server: &mut Server,
            max_sse_event_size: usize,
        ) -> HttpClientTransport {
            let mut transport = HttpClientTransport::with_config(
                &server.url,
                HttpClientConfig {
                    max_sse_event_size,
                    auto_sse: true,
                    sse_reconnect: true,
                    sse_reconnect_delay: Duration::from_millis(10),
                    max_sse_reconnect_attempts: 1,
                    request_timeout: WAIT,
                    ..Default::default()
                },
            );
            transport
                .send(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#)
                .await
                .unwrap();
            assert_eq!(next_frame(&mut transport).await["id"], 1);
            assert_eq!(server.next_get().await, None, "the first GET has no cursor");
            transport
        }

        /// Run a stream through the GET listener and return the
        /// `Last-Event-ID` of the reconnect, having checked that exactly
        /// `notes` notifications were delivered.
        async fn reconnect_after_get_stream(chunks: Vec<Vec<u8>>, notes: usize) -> Option<String> {
            let mut server = serve(chunks, Vec::new()).await;
            let mut transport = connect(&mut server).await;
            server.release.notify_one();
            let resumed = server.next_get().await;

            for _ in 0..notes {
                let frame = next_frame(&mut transport).await;
                assert_eq!(frame["method"], "notifications/message");
            }
            let extra = tokio::time::timeout(Duration::from_millis(50), transport.recv()).await;
            assert!(extra.is_err(), "spurious frame: {extra:?}");
            resumed
        }

        /// How request 2 must settle.
        #[derive(Clone, Copy)]
        enum Settled {
            /// With the server's own reply.
            Reply,
            /// With the failure the client reports for a stream that ended
            /// before its reply.
            StreamEndedEarly,
        }

        /// Send request 2 and read frames until it settles, checking that
        /// it settled as `settled` and that exactly `notes` notifications
        /// came first.
        async fn settle_request(
            transport: &mut HttpClientTransport,
            notes: usize,
            settled: Settled,
        ) {
            transport
                .send(r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#)
                .await
                .unwrap();
            let mut seen = 0;
            let frame = loop {
                let frame = next_frame(transport).await;
                if frame["id"] == 2 {
                    break frame;
                }
                assert_eq!(frame["method"], "notifications/message", "got {frame}");
                seen += 1;
            };
            assert_eq!(seen, notes, "notifications delivered before the reply");
            match settled {
                Settled::Reply => {
                    assert_eq!(
                        frame,
                        serde_json::from_str::<serde_json::Value>(REPLY).unwrap(),
                        "the request must settle with the server's reply"
                    );
                }
                Settled::StreamEndedEarly => {
                    assert!(frame.get("result").is_none(), "got {frame}");
                    assert_eq!(
                        frame["error"]["message"],
                        "server closed the response stream before the final reply",
                        "got {frame}"
                    );
                }
            }
        }

        /// Run a stream through a POST's response reader, then make the
        /// listener reconnect and return its `Last-Event-ID`, having checked
        /// how request 2 settled and that exactly `notes` notifications came
        /// first.
        async fn reconnect_after_post_stream(
            chunks: Vec<Vec<u8>>,
            notes: usize,
            settled: Settled,
        ) -> Option<String> {
            let mut server = serve(Vec::new(), chunks).await;
            let mut transport = connect(&mut server).await;
            settle_request(&mut transport, notes, settled).await;

            // The POST stream is done. End the listener's first GET so it
            // reconnects with whatever cursor the POST left.
            server.release.notify_one();
            server.next_get().await
        }

        #[tokio::test]
        async fn get_stream_cursor_is_sent_on_the_next_get() {
            let mut wrong = Vec::new();
            for case in cases() {
                let (stream, notes) = stream_of(&case, false);
                for (i, chunks) in chunkings(&stream).into_iter().enumerate() {
                    let resumed = reconnect_after_get_stream(chunks, notes).await;
                    if resumed.as_deref() != case.expected {
                        wrong.push(format!(
                            "{} (chunking {i}): sent {resumed:?}, expected {:?}",
                            case.name, case.expected
                        ));
                    }
                }
            }
            assert!(
                wrong.is_empty(),
                "{} wrong:\n{}",
                wrong.len(),
                wrong.join("\n")
            );
        }

        #[tokio::test]
        async fn post_stream_cursor_is_sent_on_the_next_get() {
            let mut wrong = Vec::new();
            for case in cases() {
                let (stream, notes) = stream_of(&case, true);
                for (i, chunks) in chunkings(&stream).into_iter().enumerate() {
                    let settled = if case.terminated {
                        Settled::Reply
                    } else {
                        Settled::StreamEndedEarly
                    };
                    let resumed = reconnect_after_post_stream(chunks, notes, settled).await;
                    if resumed.as_deref() != case.expected {
                        wrong.push(format!(
                            "{} (chunking {i}): sent {resumed:?}, expected {:?}",
                            case.name, case.expected
                        ));
                    }
                }
            }
            assert!(
                wrong.is_empty(),
                "{} wrong:\n{}",
                wrong.len(),
                wrong.join("\n")
            );
        }

        /// The POST reader stops at its terminal reply, so a clear after
        /// the reply is not applied, whether it arrived in the same chunk
        /// as the reply or would have arrived in a later one.
        #[tokio::test]
        async fn post_stream_ignores_a_clear_after_the_terminal_reply() {
            let reply = format!("id: old\ndata: {REPLY}\n\n");
            let one_chunk = vec![format!("{reply}id:\n\n").into_bytes()];
            let split_after_reply = vec![reply.into_bytes(), b"id:\n\n".to_vec()];
            for (name, chunks) in [("one chunk", one_chunk), ("split", split_after_reply)] {
                let resumed = reconnect_after_post_stream(chunks, 0, Settled::Reply).await;
                assert_eq!(resumed.as_deref(), Some("old"), "{name}");
            }
        }

        /// A reply is delivered even when an oversized event follows it,
        /// whether the two share a chunk or not. Reporting the size error
        /// ahead of the events already completed in the chunk would fail a
        /// request the server had answered.
        #[tokio::test]
        async fn post_reply_survives_an_oversized_event_after_it() {
            const LIMIT: usize = 256;
            let reply = format!("id: old\ndata: {REPLY}\n\n");
            assert!(reply.len() < LIMIT, "test setup: the reply fits");
            let big = "x".repeat(4 * LIMIT);
            for tail in [
                format!("id: {big}\n"),
                format!("id: {big}\n\n"),
                format!("data: {big}\n"),
                format!("data: {big}"),
            ] {
                let one_chunk = vec![format!("{reply}{tail}").into_bytes()];
                let split_after_reply = vec![reply.clone().into_bytes(), tail.clone().into_bytes()];
                for (name, chunks) in [("one chunk", one_chunk), ("split", split_after_reply)] {
                    let mut server = serve(Vec::new(), chunks).await;
                    let mut transport = connect_with_limit(&mut server, LIMIT).await;
                    settle_request(&mut transport, 0, Settled::Reply).await;

                    server.release.notify_one();
                    assert_eq!(
                        server.next_get().await.as_deref(),
                        Some("old"),
                        "{:?} {name}",
                        &tail[..6]
                    );
                }
            }
        }

        /// An ID and data that exceed the limit only together fail the
        /// request whether the block arrives in one chunk or split before
        /// its blank line, and the oversized ID never becomes the cursor.
        #[tokio::test]
        async fn post_id_plus_data_over_the_limit_fails_in_both_layouts() {
            const LIMIT: usize = 256;
            let id = "i".repeat(LIMIT - 20);
            let block = format!("id: {id}\ndata: {REPLY}\n");
            assert!(id.len() < LIMIT && REPLY.len() < LIMIT, "test setup");
            assert!(id.len() + REPLY.len() > LIMIT, "test setup");
            let one_chunk = vec![format!("{block}\n").into_bytes()];
            let split_before_blank = vec![block.into_bytes(), b"\n".to_vec()];
            for (name, chunks) in [("one chunk", one_chunk), ("split", split_before_blank)] {
                let mut server = serve(Vec::new(), chunks).await;
                let mut transport = connect_with_limit(&mut server, LIMIT).await;
                transport
                    .send(r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#)
                    .await
                    .unwrap();
                let frame = next_frame(&mut transport).await;
                assert_eq!(frame["id"], 2, "{name}: got {frame}");
                assert!(frame.get("result").is_none(), "{name}: got {frame}");
                let message = frame["error"]["message"].as_str().unwrap_or_default();
                assert!(
                    message.contains("exceeds") || message.contains("too large"),
                    "{name}: got {frame}"
                );

                server.release.notify_one();
                assert_eq!(server.next_get().await, None, "{name}");
            }
        }
    }
}
