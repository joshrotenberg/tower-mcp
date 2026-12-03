//! JSON-RPC 2.0 service layer
//!
//! Provides a Tower [`Layer`] and [`Service`] for JSON-RPC framing of MCP requests.
//!
//! - [`JsonRpcLayer`] - Tower layer for [`ServiceBuilder`](tower::ServiceBuilder) composition
//! - [`JsonRpcService`] - Tower service wrapping an MCP router
//!
//! The service handles:
//! - Single request processing
//! - Exact-revision batch policy and concurrent request-batch execution
//! - JSON-RPC version validation
//! - Error conversion to JSON-RPC error responses

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, RwLock};
use std::task::{Context, Poll};

use tower::{Layer, ServiceExt};
use tower_service::Service;

use crate::context::CancellationToken;
use crate::error::{Error, JsonRpcError, Result};
#[cfg(feature = "http")]
use crate::inspection::JsonRpcPayload;
use crate::inspection::{
    McpDirection, McpInspection, McpInspectionError, McpInspectionErrorKind, McpInspector,
    McpProtocolRevision,
};
use crate::protocol::{
    JsonRpcMessage, JsonRpcRequest, JsonRpcResponse, JsonRpcResponseMessage, McpRequest, ResultType,
};
use crate::router::{
    ConnectionCancellation, Extensions, PeerCancelled, RouterRequest, RouterResponse,
};
use crate::{ProtocolSupport, ProtocolSupportError};

#[cfg(feature = "websocket")]
type AdmittedRequests = std::collections::HashMap<crate::protocol::RequestId, PeerCancelled>;

/// Tower layer that adds JSON-RPC 2.0 framing to an MCP service.
///
/// This is the standard way to compose `JsonRpcService` with other tower
/// middleware via [`ServiceBuilder`](tower::ServiceBuilder).
///
/// # Example
///
/// ```rust
/// use tower::ServiceBuilder;
/// use tower_mcp::{McpRouter, JsonRpcLayer, JsonRpcService};
///
/// let router = McpRouter::new().server_info("my-server", "1.0.0");
///
/// // Compose with ServiceBuilder
/// let service = ServiceBuilder::new()
///     .layer(JsonRpcLayer::new())
///     .service(router);
/// ```
#[derive(Debug, Clone, Copy, Default)]
pub struct JsonRpcLayer {
    _priv: (),
}

impl JsonRpcLayer {
    /// Create a new `JsonRpcLayer`.
    pub fn new() -> Self {
        Self { _priv: () }
    }
}

impl<S> Layer<S> for JsonRpcLayer {
    type Service = JsonRpcService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        JsonRpcService::new(inner)
    }
}

/// Service that handles JSON-RPC framing.
///
/// Wraps an MCP service and handles JSON-RPC request/response conversion.
/// Supports single requests for every implemented revision. Request batches
/// are accepted only after the exact runtime revision is known to be
/// `2025-03-26`; later MCP revisions removed top-level JSON-RPC batching.
///
/// Can be created directly via [`JsonRpcService::new`] or through the
/// [`JsonRpcLayer`] for [`ServiceBuilder`](tower::ServiceBuilder) composition.
///
/// # Example
///
/// ```rust
/// use tower_mcp::{McpRouter, JsonRpcService};
///
/// let router = McpRouter::new().server_info("my-server", "1.0.0");
/// let service = JsonRpcService::new(router);
/// ```
pub struct JsonRpcService<S> {
    inner: S,
    extensions: Extensions,
    protocol_support: ProtocolSupport,
    negotiated_revision: Arc<RwLock<Option<McpProtocolRevision>>>,
    #[cfg(feature = "websocket")]
    admitted_requests: Option<Arc<AdmittedRequests>>,
}

impl<S> JsonRpcService<S> {
    /// Create a new JSON-RPC service wrapping the given inner service
    pub fn new(inner: S) -> Self {
        Self {
            inner,
            extensions: Extensions::new(),
            protocol_support: ProtocolSupport::default(),
            negotiated_revision: Arc::new(RwLock::new(None)),
            #[cfg(feature = "websocket")]
            admitted_requests: None,
        }
    }

    /// Set extensions to inject into every `RouterRequest` created by this service.
    ///
    /// This is used by transports to bridge data (e.g., `TokenClaims`) from the
    /// HTTP/WebSocket layer into the MCP request pipeline.
    pub fn with_extensions(mut self, ext: Extensions) -> Self {
        self.extensions = ext;
        self
    }

    /// Give every request this service dispatches a cancellation token that is
    /// a child of `token`, so cancelling `token` reaches all of them (#1557).
    pub(crate) fn with_connection_cancellation(mut self, token: CancellationToken) -> Self {
        self.extensions.insert(ConnectionCancellation(token));
        self
    }

    #[cfg(feature = "websocket")]
    pub(crate) fn with_admitted_requests(mut self, requests: AdmittedRequests) -> Self {
        self.admitted_requests = Some(Arc::new(requests));
        self
    }

    fn peer_cancellation(&self, _request: &JsonRpcRequest) -> PeerCancelled {
        #[cfg(feature = "websocket")]
        if let Some(peer) = self
            .admitted_requests
            .as_ref()
            .and_then(|requests| requests.get(&_request.id))
        {
            return peer.clone();
        }
        PeerCancelled::default()
    }

    /// Set the exact protocol versions this service accepts and advertises.
    ///
    /// The default enables every protocol implementation compiled into
    /// `tower-mcp`. Transports expose the same policy so applications can
    /// narrow support per server instance.
    pub fn protocol_support(mut self, support: ProtocolSupport) -> Self {
        self.protocol_support = support;
        self
    }

    /// Construct and set an exact runtime protocol-version allow-list.
    pub fn protocol_versions<I, V>(
        self,
        versions: I,
    ) -> std::result::Result<Self, ProtocolSupportError>
    where
        I: IntoIterator<Item = V>,
        V: Into<String>,
    {
        Ok(self.protocol_support(ProtocolSupport::try_new(versions)?))
    }

    pub(crate) fn configured_protocol_support(&self) -> &ProtocolSupport {
        &self.protocol_support
    }

    /// Validate a decoded inbound value using the exact runtime revision.
    ///
    /// Per-request metadata wins for the final protocol. Legacy traffic uses
    /// the revision captured from a successful `initialize` response. A
    /// single-version runtime policy is also exact; an allowlist with several
    /// versions is never used to guess batch semantics.
    pub(crate) fn inspect_incoming_value(
        &self,
        value: &serde_json::Value,
        direction: McpDirection,
    ) -> std::result::Result<McpInspection, JsonRpcError> {
        let protocol_support = self
            .extensions
            .get::<ProtocolSupport>()
            .unwrap_or(&self.protocol_support);
        let revision = self.resolve_revision(value, protocol_support)?;
        inspect_runtime_value(value, revision, protocol_support, direction)
    }

    /// Pin an already-negotiated revision supplied by a transport session.
    #[cfg_attr(not(feature = "http"), allow(dead_code))]
    pub(crate) fn with_negotiated_protocol_version(self, version: &str) -> Self {
        if let Ok(revision) = version.parse()
            && let Ok(mut selected) = self.negotiated_revision.write()
        {
            *selected = Some(revision);
        }
        self
    }

    fn resolve_revision(
        &self,
        value: &serde_json::Value,
        protocol_support: &ProtocolSupport,
    ) -> std::result::Result<McpProtocolRevision, JsonRpcError> {
        if let Some(items) = value.as_array() {
            let mut declared = items.iter().filter_map(|item| {
                item.pointer("/params/_meta/io.modelcontextprotocol~1protocolVersion")
                    .and_then(serde_json::Value::as_str)
            });
            if let Some(version) = declared.next() {
                if declared.any(|candidate| candidate != version) {
                    return Err(JsonRpcError::invalid_request(
                        "A JSON-RPC batch cannot mix MCP protocol revisions",
                    ));
                }
                return allowed_revision(version, protocol_support);
            }
        }

        if let Some(version) = value
            .pointer("/params/_meta/io.modelcontextprotocol~1protocolVersion")
            .and_then(serde_json::Value::as_str)
        {
            return allowed_revision(version, protocol_support);
        }

        if value.get("method").and_then(serde_json::Value::as_str) == Some("initialize") {
            let requested = value
                .pointer("/params/protocolVersion")
                .and_then(serde_json::Value::as_str);
            let selected = requested
                .filter(|version| {
                    crate::protocol::SUPPORTED_PROTOCOL_VERSIONS.contains(version)
                        && protocol_support.contains(version)
                })
                .or_else(|| {
                    protocol_support.versions().iter().find_map(|version| {
                        crate::protocol::SUPPORTED_PROTOCOL_VERSIONS
                            .contains(&version.as_str())
                            .then_some(version.as_str())
                    })
                })
                .ok_or_else(|| {
                    JsonRpcError::unsupported_protocol_version(
                        requested.unwrap_or("unknown"),
                        protocol_support.versions().iter().map(String::as_str),
                    )
                })?;
            return allowed_revision(selected, protocol_support);
        }

        if let Some(revision) = self
            .extensions
            .get::<McpProtocolRevision>()
            .copied()
            .or_else(|| {
                self.negotiated_revision
                    .read()
                    .ok()
                    .and_then(|revision| *revision)
            })
        {
            if protocol_support.contains(revision.as_str()) {
                return Ok(revision);
            }
            return Err(JsonRpcError::unsupported_protocol_version(
                revision.as_str(),
                protocol_support.versions().iter().map(String::as_str),
            ));
        }

        if protocol_support.versions().len() == 1 {
            return allowed_revision(protocol_support.preferred(), protocol_support);
        }

        if value.is_array() {
            return Err(JsonRpcError::invalid_request(
                "Cannot determine the exact MCP revision for a batch before protocol negotiation",
            ));
        }

        // Before legacy initialization only version-invariant single calls
        // such as `ping` are meaningful. Use the most-preferred enabled
        // legacy implementation for their semantic profile; initialization
        // itself is handled above and records the actual negotiated revision.
        let provisional = protocol_support
            .versions()
            .iter()
            .find(|version| {
                crate::protocol::SUPPORTED_PROTOCOL_VERSIONS.contains(&version.as_str())
            })
            .ok_or_else(|| {
                JsonRpcError::invalid_request(
                    "Request does not declare an MCP revision and no legacy revision is enabled",
                )
            })?;
        allowed_revision(provisional, protocol_support)
    }

    /// Validate the lifecycle metadata on a request without dispatching it.
    ///
    /// Long-lived transport-owned requests such as `subscriptions/listen`
    /// need to be accepted by the binding before they reach the ordinary
    /// request/response router. Keeping this validation here ensures those
    /// transport paths honor the same runtime protocol allow-list and modern
    /// metadata rules as [`Self::call_single`].
    #[cfg(feature = "stateless")]
    pub(crate) fn validate_request_protocol(
        &self,
        req: &JsonRpcRequest,
    ) -> std::result::Result<Option<String>, JsonRpcError> {
        req.validate()?;
        let value = serde_json::to_value(req)
            .map_err(|error| JsonRpcError::invalid_request(error.to_string()))?;
        self.inspect_incoming_value(&value, McpDirection::ClientToServer)?;
        let mut extensions = self.extensions.clone();
        let protocol_support = extensions
            .get::<ProtocolSupport>()
            .cloned()
            .unwrap_or_else(|| self.protocol_support.clone());
        prepare_modern_request(req, &mut extensions, &protocol_support)
    }

    /// Process a single JSON-RPC request
    pub async fn call_single(&mut self, req: JsonRpcRequest) -> Result<JsonRpcResponse>
    where
        S: Service<RouterRequest, Response = RouterResponse, Error = std::convert::Infallible>
            + Clone
            + Send
            + 'static,
        S::Future: Send,
    {
        process_single_request(
            self.inner.clone(),
            req,
            self.extensions.clone(),
            self.protocol_support.clone(),
            self.negotiated_revision.clone(),
        )
        .await
    }

    /// Process a single request, or report that the peer cancelled it.
    ///
    /// Returns `Ok(None)` when `notifications/cancelled` reached the request
    /// while it was in flight. MCP asks a receiver not to answer a request the
    /// sender has cancelled, so a transport that can leave a request
    /// unanswered writes nothing for `None` (#1547). [`Self::call_single`]
    /// keeps answering every request, for callers that cannot.
    pub(crate) async fn call_single_answerable(
        &mut self,
        req: JsonRpcRequest,
    ) -> Result<Option<JsonRpcResponse>>
    where
        S: Service<RouterRequest, Response = RouterResponse, Error = std::convert::Infallible>
            + Clone
            + Send
            + 'static,
        S::Future: Send,
    {
        let peer_cancelled = self.peer_cancellation(&req);
        process_answerable_request(
            self.inner.clone(),
            req,
            self.extensions.clone(),
            self.protocol_support.clone(),
            self.negotiated_revision.clone(),
            peer_cancelled,
        )
        .await
    }

    /// Process a `2025-03-26` batch of JSON-RPC requests concurrently.
    ///
    /// The exact revision must have been negotiated by `initialize`, supplied
    /// by a transport session, or be the sole entry in [`ProtocolSupport`].
    /// Later revisions return an invalid-request error.
    pub async fn call_batch(
        &mut self,
        requests: Vec<JsonRpcRequest>,
    ) -> Result<Vec<JsonRpcResponse>>
    where
        S: Service<RouterRequest, Response = RouterResponse, Error = std::convert::Infallible>
            + Clone
            + Send
            + 'static,
        S::Future: Send,
    {
        let responses = self.run_batch(requests, false).await?;
        Ok(responses.into_iter().flatten().collect())
    }

    /// [`Self::call_batch`] that leaves out the members the peer cancelled.
    pub(crate) async fn call_batch_answerable(
        &mut self,
        requests: Vec<JsonRpcRequest>,
    ) -> Result<Vec<JsonRpcResponse>>
    where
        S: Service<RouterRequest, Response = RouterResponse, Error = std::convert::Infallible>
            + Clone
            + Send
            + 'static,
        S::Future: Send,
    {
        let responses = self.run_batch(requests, true).await?;
        Ok(responses.into_iter().flatten().collect())
    }

    /// Run a batch concurrently. A `None` member is one the peer cancelled,
    /// which only happens when `answerable` asks for that to be tracked.
    async fn run_batch(
        &mut self,
        requests: Vec<JsonRpcRequest>,
        answerable: bool,
    ) -> Result<Vec<Option<JsonRpcResponse>>>
    where
        S: Service<RouterRequest, Response = RouterResponse, Error = std::convert::Infallible>
            + Clone
            + Send
            + 'static,
        S::Future: Send,
    {
        if requests.is_empty() {
            return Err(Error::JsonRpc(JsonRpcError::invalid_request(
                "Empty batch request",
            )));
        }

        let value = serde_json::to_value(JsonRpcMessage::Batch(requests.clone()))
            .map_err(Error::Serialization)?;
        self.inspect_incoming_value(&value, McpDirection::ClientToServer)
            .map_err(Error::JsonRpc)?;

        // Process all requests concurrently
        let futures: Vec<_> = requests
            .into_iter()
            .map(|req| {
                let inner = self.inner.clone();
                let extensions = self.extensions.clone();
                let protocol_support = self.protocol_support.clone();
                let negotiated_revision = self.negotiated_revision.clone();
                let req_id = req.id.clone();
                let peer_cancelled = answerable.then(|| self.peer_cancellation(&req));
                async move {
                    let result = if let Some(peer_cancelled) = peer_cancelled {
                        process_answerable_request(
                            inner,
                            req,
                            extensions,
                            protocol_support,
                            negotiated_revision,
                            peer_cancelled,
                        )
                        .await
                    } else {
                        process_single_request(
                            inner,
                            req,
                            extensions,
                            protocol_support,
                            negotiated_revision,
                        )
                        .await
                        .map(Some)
                    };
                    match result {
                        Ok(resp) => resp,
                        Err(e) => {
                            // Convert errors to error responses instead of dropping
                            Some(JsonRpcResponse::error(
                                Some(req_id),
                                JsonRpcError::internal_error(e.to_string()),
                            ))
                        }
                    }
                }
            })
            .collect();

        // Results will never be empty since we converted all errors to responses
        Ok(futures::future::join_all(futures).await)
    }

    /// Process a JSON-RPC message (single or batch)
    pub async fn call_message(&mut self, msg: JsonRpcMessage) -> Result<JsonRpcResponseMessage>
    where
        S: Service<RouterRequest, Response = RouterResponse, Error = std::convert::Infallible>
            + Clone
            + Send
            + 'static,
        S::Future: Send,
    {
        match msg {
            JsonRpcMessage::Single(req) => {
                let response = self.call_single(req).await?;
                Ok(JsonRpcResponseMessage::Single(response))
            }
            JsonRpcMessage::Batch(requests) => match self.call_batch(requests).await {
                Ok(responses) => Ok(JsonRpcResponseMessage::Batch(responses)),
                Err(Error::JsonRpc(error)) => Ok(JsonRpcResponseMessage::Single(
                    JsonRpcResponse::error(None, error),
                )),
                Err(error) => Err(error),
            },
            _ => Ok(JsonRpcResponseMessage::Single(JsonRpcResponse::error(
                None,
                JsonRpcError::invalid_request("Unsupported message type"),
            ))),
        }
    }

    /// Process a JSON-RPC message, or report that the peer cancelled all of it.
    ///
    /// Returns `Ok(None)` when every request in the message was cancelled by
    /// the peer while in flight, so a transport writes no frame (#1547). A
    /// batch with some cancelled members answers the rest.
    pub(crate) async fn call_message_answerable(
        &mut self,
        msg: JsonRpcMessage,
    ) -> Result<Option<JsonRpcResponseMessage>>
    where
        S: Service<RouterRequest, Response = RouterResponse, Error = std::convert::Infallible>
            + Clone
            + Send
            + 'static,
        S::Future: Send,
    {
        match msg {
            JsonRpcMessage::Single(req) => Ok(self
                .call_single_answerable(req)
                .await?
                .map(JsonRpcResponseMessage::Single)),
            JsonRpcMessage::Batch(requests) => match self.call_batch_answerable(requests).await {
                Ok(responses) if responses.is_empty() => Ok(None),
                Ok(responses) => Ok(Some(JsonRpcResponseMessage::Batch(responses))),
                Err(Error::JsonRpc(error)) => Ok(Some(JsonRpcResponseMessage::Single(
                    JsonRpcResponse::error(None, error),
                ))),
                Err(error) => Err(error),
            },
            _ => Ok(Some(JsonRpcResponseMessage::Single(
                JsonRpcResponse::error(
                    None,
                    JsonRpcError::invalid_request("Unsupported message type"),
                ),
            ))),
        }
    }
}

impl<S> Clone for JsonRpcService<S>
where
    S: Clone,
{
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            extensions: self.extensions.clone(),
            protocol_support: self.protocol_support.clone(),
            negotiated_revision: self.negotiated_revision.clone(),
            #[cfg(feature = "websocket")]
            admitted_requests: self.admitted_requests.clone(),
        }
    }
}

impl<S> Service<JsonRpcRequest> for JsonRpcService<S>
where
    S: Service<RouterRequest, Response = RouterResponse, Error = std::convert::Infallible>
        + Clone
        + Send
        + 'static,
    S::Future: Send,
{
    type Response = JsonRpcResponse;
    type Error = Error;
    type Future =
        Pin<Box<dyn Future<Output = std::result::Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<std::result::Result<(), Self::Error>> {
        self.inner.poll_ready(cx).map_err(|_| unreachable!())
    }

    fn call(&mut self, req: JsonRpcRequest) -> Self::Future {
        let mut service = self.clone();
        Box::pin(async move { service.call_single(req).await })
    }
}

/// Service implementation for JSON-RPC batch requests
impl<S> Service<JsonRpcMessage> for JsonRpcService<S>
where
    S: Service<RouterRequest, Response = RouterResponse, Error = std::convert::Infallible>
        + Clone
        + Send
        + 'static,
    S::Future: Send,
{
    type Response = JsonRpcResponseMessage;
    type Error = Error;
    type Future =
        Pin<Box<dyn Future<Output = std::result::Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<std::result::Result<(), Self::Error>> {
        self.inner.poll_ready(cx).map_err(|_| unreachable!())
    }

    fn call(&mut self, msg: JsonRpcMessage) -> Self::Future {
        let mut service = self.clone();
        Box::pin(async move { service.call_message(msg).await })
    }
}

/// Process a single request, reporting `None` if the peer cancelled it.
///
/// Registers a [`PeerCancelled`] for the router to set when
/// `notifications/cancelled` finds this request in flight, then reads it once
/// the response exists. `initialize` is left untracked: the spec says it MUST
/// NOT be cancelled, so it is always answered.
async fn process_answerable_request<S>(
    inner: S,
    req: JsonRpcRequest,
    mut extensions: Extensions,
    configured_protocol_support: ProtocolSupport,
    negotiated_revision: Arc<RwLock<Option<McpProtocolRevision>>>,
    peer_cancelled: PeerCancelled,
) -> std::result::Result<Option<JsonRpcResponse>, Error>
where
    S: Service<RouterRequest, Response = RouterResponse, Error = std::convert::Infallible>
        + Clone
        + Send
        + 'static,
    S::Future: Send,
{
    let method_is_cancellable = req.method != "initialize";
    if method_is_cancellable {
        if peer_cancelled.is_marked() {
            return Ok(None);
        }
        extensions.insert(peer_cancelled.clone());
    }
    let id = req.id.clone();
    let response = process_single_request(
        inner,
        req,
        extensions,
        configured_protocol_support,
        negotiated_revision,
    )
    .await;
    if method_is_cancellable && peer_cancelled.is_marked() {
        tracing::debug!(request_id = ?id, "Not answering a request the peer cancelled");
        return Ok(None);
    }
    response.map(Some)
}

/// Helper function to process a single JSON-RPC request
async fn process_single_request<S>(
    inner: S,
    req: JsonRpcRequest,
    mut extensions: Extensions,
    configured_protocol_support: ProtocolSupport,
    negotiated_revision: Arc<RwLock<Option<McpProtocolRevision>>>,
) -> std::result::Result<JsonRpcResponse, Error>
where
    S: Service<RouterRequest, Response = RouterResponse, Error = std::convert::Infallible>
        + Clone
        + Send
        + 'static,
    S::Future: Send,
{
    // Validate JSON-RPC version
    if let Err(e) = req.validate() {
        return Ok(JsonRpcResponse::error(Some(req.id), e));
    }

    let method = req.method.clone();
    #[cfg(feature = "stateless")]
    let request_id = req.id.clone();
    let protocol_support = extensions
        .get::<ProtocolSupport>()
        .cloned()
        .unwrap_or(configured_protocol_support);
    extensions.insert(protocol_support.clone());

    let inspection_service = JsonRpcService {
        inner: inner.clone(),
        extensions: extensions.clone(),
        protocol_support: protocol_support.clone(),
        negotiated_revision: negotiated_revision.clone(),
        #[cfg(feature = "websocket")]
        admitted_requests: None,
    };
    let request_value = serde_json::to_value(&req).map_err(Error::Serialization)?;
    if let Err(error) =
        inspection_service.inspect_incoming_value(&request_value, McpDirection::ClientToServer)
    {
        return Ok(JsonRpcResponse::error(Some(req.id), error));
    }

    #[cfg(feature = "stateless")]
    let protocol_version = match prepare_modern_request(&req, &mut extensions, &protocol_support) {
        Ok(version) => version,
        Err(error) => return Ok(JsonRpcResponse::error(Some(request_id), error)),
    };
    #[cfg(not(feature = "stateless"))]
    let protocol_version: Option<String> = None;

    // `_meta` is available on both protocol revisions, so this runs for every
    // request that reaches the service.
    if let Some(meta) = req.params.as_ref().and_then(|params| params.get("_meta")) {
        // SEP-414: `traceparent` / `tracestate`.
        if let Some(trace_context) = crate::trace_context::TraceContext::from_meta(meta) {
            extensions.insert(trace_context);
        }
        if let Some(meta) = meta.as_object() {
            extensions.insert(crate::context::RawRequestMeta(meta.clone()));
        }
    }

    // Parse the MCP request from JSON-RPC
    let mcp_request = match McpRequest::from_jsonrpc(&req) {
        Ok(r) => r,
        Err(e) => {
            return Ok(JsonRpcResponse::error(
                Some(req.id),
                JsonRpcError::invalid_params(e.to_string()),
            ));
        }
    };

    // Create router request
    let router_req = RouterRequest {
        id: req.id,
        inner: mcp_request,
        extensions,
    };

    // Call the inner service (oneshot handles poll_ready)
    let response = inner.oneshot(router_req).await.unwrap(); // Infallible

    // Convert to JSON-RPC response
    let mut response = response.into_jsonrpc();
    if method == "initialize"
        && let JsonRpcResponse::Result(result) = &response
        && let Some(version) = result
            .result
            .get("protocolVersion")
            .and_then(serde_json::Value::as_str)
        && protocol_support.contains(version)
        && let Ok(revision) = version.parse::<McpProtocolRevision>()
        && let Ok(mut selected) = negotiated_revision.write()
    {
        *selected = Some(revision);
    }
    if let Some(version) = protocol_version.as_deref() {
        apply_protocol_result_fields(&mut response, &method, version);
    }
    Ok(response)
}

fn allowed_revision(
    version: &str,
    protocol_support: &ProtocolSupport,
) -> std::result::Result<McpProtocolRevision, JsonRpcError> {
    if !protocol_support.contains(version) {
        return Err(JsonRpcError::unsupported_protocol_version(
            version,
            protocol_support.versions().iter().map(String::as_str),
        ));
    }
    version.parse().map_err(|_| {
        JsonRpcError::unsupported_protocol_version(
            version,
            protocol_support.versions().iter().map(String::as_str),
        )
    })
}

/// Apply the shared types-only MCP profile after runtime policy has selected
/// one exact revision.
pub(crate) fn inspect_runtime_value(
    value: &serde_json::Value,
    revision: McpProtocolRevision,
    protocol_support: &ProtocolSupport,
    direction: McpDirection,
) -> std::result::Result<McpInspection, JsonRpcError> {
    runtime_inspector(revision, protocol_support)?
        .inspect(value, Some(direction))
        .map_err(inspection_error_to_json_rpc)
}

/// Apply the runtime revision's MCP rules to an already decoded envelope or
/// batch, returning the typed payload for dispatch.
#[cfg(feature = "http")]
pub(crate) fn inspect_runtime_payload(
    payload: JsonRpcPayload,
    revision: McpProtocolRevision,
    protocol_support: &ProtocolSupport,
    direction: McpDirection,
) -> std::result::Result<JsonRpcPayload, JsonRpcError> {
    runtime_inspector(revision, protocol_support)?
        .inspect_payload(payload, Some(direction))
        .map(McpInspection::into_payload)
        .map_err(inspection_error_to_json_rpc)
}

fn runtime_inspector(
    revision: McpProtocolRevision,
    protocol_support: &ProtocolSupport,
) -> std::result::Result<McpInspector, JsonRpcError> {
    if !protocol_support.contains(revision.as_str()) {
        return Err(JsonRpcError::unsupported_protocol_version(
            revision.as_str(),
            protocol_support.versions().iter().map(String::as_str),
        ));
    }
    Ok(McpInspector::for_revision(revision))
}

fn inspection_error_to_json_rpc(error: McpInspectionError) -> JsonRpcError {
    match error.kind() {
        McpInspectionErrorKind::MissingParams | McpInspectionErrorKind::InvalidParams => {
            JsonRpcError::invalid_params(error.to_string())
        }
        McpInspectionErrorKind::UnsupportedProfile => JsonRpcError::unsupported_protocol_version(
            error.revision().unwrap_or("unknown"),
            crate::inspection::MCP_INSPECTION_PROFILES.iter().copied(),
        ),
        McpInspectionErrorKind::JsonRpc
        | McpInspectionErrorKind::BatchUnavailable
        | McpInspectionErrorKind::InitializeInBatch
        | McpInspectionErrorKind::MessageKindMismatch
        | McpInspectionErrorKind::DirectionMismatch => {
            JsonRpcError::invalid_request(error.to_string())
        }
        _ => JsonRpcError::invalid_request(error.to_string()),
    }
}

/// Validate a request using the final per-request metadata lifecycle.
///
/// The protocol-version key is the era discriminator on transports without
/// headers (stdio and custom bindings). Legacy initialize traffic can coexist
/// on the same connection because requests without that key retain the
/// sessionful path.
#[cfg(feature = "stateless")]
fn prepare_modern_request(
    req: &JsonRpcRequest,
    extensions: &mut Extensions,
    protocol_support: &ProtocolSupport,
) -> std::result::Result<Option<String>, JsonRpcError> {
    let Some(params) = req.params.as_ref() else {
        return Ok(None);
    };
    let Some(meta_value) = params.as_object().and_then(|params| params.get("_meta")) else {
        return Ok(None);
    };
    let claims_modern = meta_value
        .as_object()
        .is_some_and(|meta| meta.contains_key("io.modelcontextprotocol/protocolVersion"));
    if !claims_modern {
        return Ok(None);
    }

    crate::protocol::validate_meta_object(meta_value)
        .map_err(|error| JsonRpcError::invalid_params(error.to_string()))?;
    let meta_object = meta_value
        .as_object()
        .expect("validate_meta_object accepted a JSON object");
    let protocol_version = meta_object
        .get("io.modelcontextprotocol/protocolVersion")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            JsonRpcError::invalid_params(
                "Missing or invalid _meta.io.modelcontextprotocol/protocolVersion",
            )
        })?;
    let client_capabilities = meta_object
        .get("io.modelcontextprotocol/clientCapabilities")
        .ok_or_else(|| {
            JsonRpcError::invalid_params("Missing _meta.io.modelcontextprotocol/clientCapabilities")
        })?;
    if !client_capabilities.is_object()
        || serde_json::from_value::<crate::protocol::ClientCapabilities>(
            client_capabilities.clone(),
        )
        .is_err()
    {
        return Err(JsonRpcError::invalid_params(
            "Invalid _meta.io.modelcontextprotocol/clientCapabilities",
        ));
    }
    if !protocol_support.contains(protocol_version) {
        return Err(JsonRpcError::unsupported_protocol_version(
            protocol_version,
            protocol_support.versions().iter().map(String::as_str),
        ));
    }
    if protocol_version == crate::protocol::PROTOCOL_VERSION_2026_07_28
        && is_removed_modern_method(&req.method)
    {
        return Err(JsonRpcError::method_not_found(&req.method));
    }

    let meta: crate::stateless::StatelessRequestMeta =
        serde_json::from_value(meta_value.clone())
            .map_err(|error| JsonRpcError::invalid_params(error.to_string()))?;
    extensions.insert(meta);
    Ok(Some(protocol_version.to_string()))
}

/// Methods present in legacy protocol unions but removed from the final core.
#[cfg(feature = "stateless")]
fn is_removed_modern_method(method: &str) -> bool {
    matches!(
        method,
        "initialize"
            | "notifications/initialized"
            | "ping"
            | "logging/setLevel"
            | "resources/subscribe"
            | "resources/unsubscribe"
            | "notifications/roots/list_changed"
    )
}

/// Fill the required 2026-07-28 result envelope immediately before it reaches
/// a JSON-RPC transport, while preserving legacy public result types.
pub(crate) fn apply_protocol_result_fields(
    response: &mut JsonRpcResponse,
    method: &str,
    protocol_version: &str,
) {
    if protocol_version != crate::protocol::PROTOCOL_VERSION_2026_07_28 {
        return;
    }

    let JsonRpcResponse::Result(result) = response else {
        return;
    };
    ResultType::Complete.stamp_into(&mut result.result, protocol_version);

    if !is_cacheable_result_method(method) {
        return;
    }
    let Some(object) = result.result.as_object_mut() else {
        return;
    };
    object
        .entry("ttlMs")
        .or_insert_with(|| serde_json::Value::Number(0.into()));
    object
        .entry("cacheScope")
        .or_insert_with(|| serde_json::Value::String("private".to_string()));
}

fn is_cacheable_result_method(method: &str) -> bool {
    matches!(
        method,
        "server/discover"
            | "tools/list"
            | "prompts/list"
            | "resources/list"
            | "resources/read"
            | "resources/templates/list"
            | "skills/list"
            | "skills/get"
            | "resources/directory/read"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::McpRouter;
    use crate::tool::ToolBuilder;
    use schemars::JsonSchema;
    use serde::Deserialize;

    #[derive(Debug, Deserialize, JsonSchema)]
    struct AddInput {
        a: i32,
        b: i32,
    }

    fn create_test_router() -> McpRouter {
        let add_tool = ToolBuilder::new("add")
            .description("Add two numbers")
            .handler(|input: AddInput| async move {
                Ok(crate::CallToolResult::text(format!(
                    "{}",
                    input.a + input.b
                )))
            })
            .build();

        McpRouter::new()
            .server_info("test-server", "1.0.0")
            .tool(add_tool)
    }

    #[tokio::test]
    async fn test_jsonrpc_service() {
        let router = create_test_router();
        let mut service = JsonRpcService::new(router.clone());

        // Initialize first
        let init_req = JsonRpcRequest::new(1, "initialize").with_params(serde_json::json!({
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": { "name": "test", "version": "1.0" }
        }));
        let resp = service.call_single(init_req).await.unwrap();
        assert!(matches!(resp, JsonRpcResponse::Result(_)));

        // Mark as initialized
        router.handle_notification(crate::protocol::McpNotification::Initialized);

        // Now list tools
        let req = JsonRpcRequest::new(2, "tools/list").with_params(serde_json::json!({}));
        let resp = service.call_single(req).await.unwrap();

        match resp {
            JsonRpcResponse::Result(r) => {
                let tools = r.result.get("tools").unwrap().as_array().unwrap();
                assert_eq!(tools.len(), 1);
            }
            JsonRpcResponse::Error(e) => panic!("Expected result, got error: {:?}", e),
            _ => panic!("unexpected response variant"),
        }
    }

    #[tokio::test]
    async fn test_batch_request() {
        let router = create_test_router();
        let mut service = JsonRpcService::new(router.clone());

        // Initialize first
        let init_req = JsonRpcRequest::new(1, "initialize").with_params(serde_json::json!({
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "test", "version": "1.0" }
        }));
        service.call_single(init_req).await.unwrap();
        router.handle_notification(crate::protocol::McpNotification::Initialized);

        // Batch request
        let requests = vec![
            JsonRpcRequest::new(2, "tools/list").with_params(serde_json::json!({})),
            JsonRpcRequest::new(3, "tools/call").with_params(serde_json::json!({
                "name": "add",
                "arguments": { "a": 1, "b": 2 }
            })),
        ];

        let responses = service.call_batch(requests).await.unwrap();
        assert_eq!(responses.len(), 2);
    }

    #[cfg(feature = "stateless")]
    #[tokio::test]
    async fn modern_batch_is_rejected_by_exact_profile() {
        let router = create_test_router();
        let mut service = JsonRpcService::new(router);
        let final_request = JsonRpcRequest::new(1, "tools/list").with_params(serde_json::json!({
            "_meta": {
                "io.modelcontextprotocol/protocolVersion":
                    crate::protocol::PROTOCOL_VERSION_2026_07_28,
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }));
        let legacy_request =
            JsonRpcRequest::new(2, "tools/list").with_params(serde_json::json!({}));

        let error = service
            .call_batch(vec![final_request, legacy_request])
            .await
            .unwrap_err();
        let Error::JsonRpc(error) = error else {
            panic!("final batch should fail with a JSON-RPC error");
        };
        assert_eq!(error.code, -32600);
        assert!(
            error
                .message
                .contains("does not permit top-level JSON-RPC batches")
        );
    }

    #[cfg(feature = "stateless")]
    #[tokio::test]
    async fn modern_request_requires_client_capabilities() {
        let router = create_test_router();
        let mut service = JsonRpcService::new(router);
        let request = JsonRpcRequest::new(1, "server/discover").with_params(serde_json::json!({
            "_meta": {
                "io.modelcontextprotocol/protocolVersion":
                    crate::protocol::PROTOCOL_VERSION_2026_07_28
            }
        }));

        let response = service.call_single(request).await.unwrap();
        let JsonRpcResponse::Error(response) = response else {
            panic!("missing clientCapabilities must be rejected");
        };
        assert_eq!(response.error.code, -32602);
        assert!(response.error.message.contains("clientCapabilities"));
        // As above: unasserted here, and dropped by the transport loops
        // (#1372).
        assert_eq!(response.id, Some(crate::protocol::RequestId::Number(1)));
    }

    #[cfg(feature = "stateless")]
    #[tokio::test]
    async fn final_only_policy_never_negotiates_final_via_initialize() {
        let router = create_test_router();
        let mut service = JsonRpcService::new(router).protocol_support(
            ProtocolSupport::try_new([crate::protocol::PROTOCOL_VERSION_2026_07_28]).unwrap(),
        );
        let request = JsonRpcRequest::new(1, "initialize").with_params(serde_json::json!({
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "legacy-client", "version": "1.0.0"}
        }));

        let response = service.call_single(request).await.unwrap();
        let JsonRpcResponse::Error(response) = response else {
            panic!("final-only policy must reject the removed initialize lifecycle");
        };
        assert_eq!(response.error.code, -32022);
        assert_eq!(
            response.error.data.unwrap()["supported"],
            serde_json::json!([crate::protocol::PROTOCOL_VERSION_2026_07_28])
        );
        // The id was asserted nowhere here, so this path could drop it
        // silently, and the transport loops did (#1372).
        assert_eq!(response.id, Some(crate::protocol::RequestId::Number(1)));
    }

    #[tokio::test]
    async fn test_empty_batch_error() {
        let router = create_test_router();
        let mut service = JsonRpcService::new(router);

        let result = service.call_batch(vec![]).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_jsonrpc_layer() {
        use tower::ServiceBuilder;

        let router = create_test_router();
        let router_clone = router.clone();

        // Build service using the layer via ServiceBuilder
        let mut service = ServiceBuilder::new()
            .layer(JsonRpcLayer::new())
            .service(router);

        // Initialize
        let init_req = JsonRpcRequest::new(1, "initialize").with_params(serde_json::json!({
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "test", "version": "1.0" }
        }));
        let resp = Service::<JsonRpcRequest>::call(&mut service, init_req)
            .await
            .unwrap();
        assert!(matches!(resp, JsonRpcResponse::Result(_)));

        router_clone.handle_notification(crate::protocol::McpNotification::Initialized);

        // List tools through the layer-composed service
        let req = JsonRpcRequest::new(2, "tools/list").with_params(serde_json::json!({}));
        let resp = Service::<JsonRpcRequest>::call(&mut service, req)
            .await
            .unwrap();

        match resp {
            JsonRpcResponse::Result(r) => {
                let tools = r.result.get("tools").unwrap().as_array().unwrap();
                assert_eq!(tools.len(), 1);
            }
            JsonRpcResponse::Error(e) => panic!("Expected result, got error: {:?}", e),
            _ => panic!("unexpected response variant"),
        }
    }

    #[test]
    fn test_jsonrpc_layer_default() {
        // JsonRpcLayer implements Default
        let _layer = JsonRpcLayer::default();
    }

    #[test]
    fn test_jsonrpc_layer_clone() {
        // JsonRpcLayer implements Clone and Copy
        let layer = JsonRpcLayer::new();
        let _cloned = layer;
        let _copied = layer;
    }

    #[tokio::test]
    async fn test_invalid_jsonrpc_version() {
        let router = create_test_router();
        let mut service = JsonRpcService::new(router);

        // Request with wrong jsonrpc version
        let req = JsonRpcRequest {
            jsonrpc: "1.0".to_string(),
            id: crate::protocol::RequestId::Number(1),
            method: "ping".to_string(),
            params: None,
        };
        let resp = service.call_single(req).await.unwrap();
        match resp {
            JsonRpcResponse::Error(e) => {
                assert_eq!(e.error.code, -32600); // Invalid request
            }
            _ => panic!("Expected error for invalid jsonrpc version"),
        }
    }

    #[tokio::test]
    async fn test_unknown_method() {
        let router = create_test_router();
        let mut service = JsonRpcService::new(router.clone());

        // Initialize
        let init_req = JsonRpcRequest::new(1, "initialize").with_params(serde_json::json!({
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": { "name": "test", "version": "1.0" }
        }));
        service.call_single(init_req).await.unwrap();
        router.handle_notification(crate::protocol::McpNotification::Initialized);

        let req = JsonRpcRequest::new(2, "nonexistent/method");
        let resp = service.call_single(req).await.unwrap();
        match resp {
            JsonRpcResponse::Error(e) => {
                assert_eq!(e.error.code, -32601); // Method not found
            }
            _ => panic!("Expected error for unknown method"),
        }
    }

    #[tokio::test]
    async fn test_invalid_params() {
        let router = create_test_router();
        let mut service = JsonRpcService::new(router.clone());

        // Initialize
        let init_req = JsonRpcRequest::new(1, "initialize").with_params(serde_json::json!({
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": { "name": "test", "version": "1.0" }
        }));
        service.call_single(init_req).await.unwrap();
        router.handle_notification(crate::protocol::McpNotification::Initialized);

        // tools/call without required "name" field
        let req = JsonRpcRequest::new(2, "tools/call").with_params(serde_json::json!({
            "wrong_field": "value"
        }));
        let resp = service.call_single(req).await.unwrap();
        match resp {
            JsonRpcResponse::Error(e) => {
                assert_eq!(e.error.code, -32602); // Invalid params
            }
            _ => panic!("Expected error for invalid params"),
        }
    }

    #[tokio::test]
    async fn exact_profile_rejects_malformed_present_params() {
        let router = create_test_router();
        let mut service = JsonRpcService::new(router.clone());
        let initialize = JsonRpcRequest::new(0, "initialize").with_params(serde_json::json!({
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "test", "version": "1.0"}
        }));
        service.call_single(initialize).await.unwrap();
        router.handle_notification(crate::protocol::McpNotification::Initialized);

        let request = JsonRpcRequest::new(1, "tools/list")
            .with_params(serde_json::json!(["not", "an", "object"]));
        let response = service.call_single(request).await.unwrap();
        let JsonRpcResponse::Error(error) = response else {
            panic!("malformed present params should be rejected");
        };
        assert_eq!(error.error.code, -32602);
        assert!(error.error.message.contains("`tools/list` params"));
    }

    #[tokio::test]
    async fn test_request_before_initialize() {
        let router = create_test_router();
        let mut service = JsonRpcService::new(router);

        // tools/list before initialize should fail
        let req = JsonRpcRequest::new(1, "tools/list").with_params(serde_json::json!({}));
        let resp = service.call_single(req).await.unwrap();
        match resp {
            JsonRpcResponse::Error(e) => {
                assert_eq!(e.error.code, -32600); // Invalid request (session not initialized)
            }
            _ => panic!("Expected error for request before initialize"),
        }
    }

    #[tokio::test]
    async fn test_ping_before_initialize() {
        let router = create_test_router();
        let mut service = JsonRpcService::new(router);

        // Ping should work even before initialize
        let req = JsonRpcRequest::new(1, "ping");
        let resp = service.call_single(req).await.unwrap();
        assert!(matches!(resp, JsonRpcResponse::Result(_)));
    }

    #[tokio::test]
    async fn test_call_message_single() {
        let router = create_test_router();
        let mut service = JsonRpcService::new(router);

        let msg = JsonRpcMessage::Single(JsonRpcRequest::new(1, "ping"));
        let resp = service.call_message(msg).await.unwrap();
        assert!(matches!(resp, JsonRpcResponseMessage::Single(_)));
    }

    #[tokio::test]
    async fn test_call_message_batch() {
        let router = create_test_router();
        let mut service = JsonRpcService::new(router.clone());

        // Initialize
        let init_req = JsonRpcRequest::new(1, "initialize").with_params(serde_json::json!({
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "test", "version": "1.0" }
        }));
        service.call_single(init_req).await.unwrap();
        router.handle_notification(crate::protocol::McpNotification::Initialized);

        let msg = JsonRpcMessage::Batch(vec![
            JsonRpcRequest::new(2, "ping"),
            JsonRpcRequest::new(3, "tools/list").with_params(serde_json::json!({})),
        ]);
        let resp = service.call_message(msg).await.unwrap();
        match resp {
            JsonRpcResponseMessage::Batch(responses) => {
                assert_eq!(responses.len(), 2);
            }
            _ => panic!("Expected batch response"),
        }
    }

    #[tokio::test]
    async fn negotiated_2025_11_rejects_batch() {
        let router = create_test_router();
        let mut service = JsonRpcService::new(router.clone());
        let init_req = JsonRpcRequest::new(1, "initialize").with_params(serde_json::json!({
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": { "name": "test", "version": "1.0" }
        }));
        service.call_single(init_req).await.unwrap();
        router.handle_notification(crate::protocol::McpNotification::Initialized);

        let message = JsonRpcMessage::Batch(vec![JsonRpcRequest::new(2, "ping")]);
        let response = service.call_message(message).await.unwrap();
        let JsonRpcResponseMessage::Single(JsonRpcResponse::Error(error)) = response else {
            panic!("2025-11-25 batch should produce one JSON-RPC error");
        };
        assert_eq!(error.error.code, -32600);
        assert!(
            error
                .error
                .message
                .contains("does not permit top-level JSON-RPC batches")
        );
    }

    #[tokio::test]
    async fn negotiated_2025_06_rejects_batch() {
        let router = create_test_router();
        let mut service = JsonRpcService::new(router.clone());
        let init_req = JsonRpcRequest::new(1, "initialize").with_params(serde_json::json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "test", "version": "1.0" }
        }));
        let init_response = service.call_single(init_req).await.unwrap();
        let JsonRpcResponse::Result(init_result) = init_response else {
            panic!("2025-06-18 initialize should succeed");
        };
        assert_eq!(init_result.result["protocolVersion"], "2025-06-18");
        router.handle_notification(crate::protocol::McpNotification::Initialized);

        let message = JsonRpcMessage::Batch(vec![JsonRpcRequest::new(2, "ping")]);
        let response = service.call_message(message).await.unwrap();
        let JsonRpcResponseMessage::Single(JsonRpcResponse::Error(error)) = response else {
            panic!("2025-06-18 batch should produce one JSON-RPC error");
        };
        assert_eq!(error.error.code, -32600);
        assert!(
            error
                .error
                .message
                .contains("does not permit top-level JSON-RPC batches")
        );
    }

    #[tokio::test]
    async fn test_call_message_empty_batch() {
        let router = create_test_router();
        let mut service = JsonRpcService::new(router);

        // Message dispatch turns a top-level batch failure into one JSON-RPC
        // error response because there are no member IDs to attach it to.
        let msg = JsonRpcMessage::Batch(vec![]);
        let result = service.call_message(msg).await.unwrap();
        let JsonRpcResponseMessage::Single(JsonRpcResponse::Error(error)) = result else {
            panic!("empty batch should produce one JSON-RPC error response");
        };
        assert_eq!(error.error.code, -32600);
    }

    #[tokio::test]
    async fn test_extensions_bridging() {
        let router = create_test_router();

        #[derive(Debug, Clone)]
        #[allow(dead_code)]
        struct TestClaim(String);

        let mut ext = Extensions::new();
        ext.insert(TestClaim("admin".to_string()));

        let mut service = JsonRpcService::new(router).with_extensions(ext);

        // Ping should work -- extensions are injected into RouterRequest
        let req = JsonRpcRequest::new(1, "ping");
        let resp = service.call_single(req).await.unwrap();
        assert!(matches!(resp, JsonRpcResponse::Result(_)));
    }

    #[tokio::test]
    async fn test_batch_with_mixed_valid_invalid() {
        let router = create_test_router();
        let mut service = JsonRpcService::new(router.clone());

        // Initialize
        let init_req = JsonRpcRequest::new(1, "initialize").with_params(serde_json::json!({
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "test", "version": "1.0" }
        }));
        service.call_single(init_req).await.unwrap();
        router.handle_notification(crate::protocol::McpNotification::Initialized);

        // Batch with one valid and one invalid request
        let requests = vec![
            JsonRpcRequest::new(2, "ping"),
            JsonRpcRequest::new(3, "nonexistent/method"),
        ];
        let responses = service.call_batch(requests).await.unwrap();
        assert_eq!(responses.len(), 2);

        // First should succeed (ping)
        assert!(matches!(&responses[0], JsonRpcResponse::Result(_)));
        // Second should be an error (method not found)
        assert!(matches!(&responses[1], JsonRpcResponse::Error(_)));
    }

    /// Stands in for a router that `notifications/cancelled` reached: marks
    /// the request's [`PeerCancelled`], if it was given one, for the ids in
    /// `cancel`, and answers with a pong either way.
    #[derive(Clone)]
    struct CancelsIds {
        cancel: Vec<i64>,
    }

    impl Service<RouterRequest> for CancelsIds {
        type Response = RouterResponse;
        type Error = std::convert::Infallible;
        type Future = std::future::Ready<std::result::Result<RouterResponse, Self::Error>>;

        fn poll_ready(
            &mut self,
            _cx: &mut Context<'_>,
        ) -> Poll<std::result::Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn call(&mut self, req: RouterRequest) -> Self::Future {
            if let crate::protocol::RequestId::Number(id) = &req.id
                && self.cancel.contains(id)
                && let Some(peer_cancelled) = req.extensions.get::<PeerCancelled>()
            {
                peer_cancelled.mark();
            }
            std::future::ready(Ok(RouterResponse {
                id: req.id,
                inner: Ok(crate::protocol::McpResponse::Pong(
                    crate::protocol::EmptyResult {},
                )),
            }))
        }
    }

    #[tokio::test]
    async fn answerable_single_is_dropped_only_when_the_peer_cancelled_it() {
        let mut cancelled = JsonRpcService::new(CancelsIds { cancel: vec![7] });
        assert!(
            cancelled
                .call_single_answerable(JsonRpcRequest::new(7, "ping"))
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            cancelled
                .call_single_answerable(JsonRpcRequest::new(8, "ping"))
                .await
                .unwrap()
                .is_some()
        );
        // The public entry point cannot leave a request unanswered, so it
        // does not track cancellation at all.
        assert!(matches!(
            cancelled
                .call_single(JsonRpcRequest::new(7, "ping"))
                .await
                .unwrap(),
            JsonRpcResponse::Result(_)
        ));
    }

    #[tokio::test]
    async fn initialize_is_answered_even_if_cancellation_arrives() {
        let mut service = JsonRpcService::new(CancelsIds { cancel: vec![1] });
        let init = JsonRpcRequest::new(1, "initialize").with_params(serde_json::json!({
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": { "name": "test", "version": "1.0" }
        }));
        assert!(
            service
                .call_single_answerable(init)
                .await
                .unwrap()
                .is_some()
        );
    }

    #[tokio::test]
    async fn answerable_batch_omits_cancelled_members() {
        let mut service = JsonRpcService::new(CancelsIds { cancel: vec![3] })
            .protocol_versions(["2025-03-26"])
            .unwrap();
        let batch = JsonRpcMessage::Batch(vec![
            JsonRpcRequest::new(2, "ping"),
            JsonRpcRequest::new(3, "ping"),
        ]);
        match service.call_message_answerable(batch).await.unwrap() {
            Some(JsonRpcResponseMessage::Batch(responses)) => {
                assert_eq!(responses.len(), 1);
                assert!(matches!(
                    &responses[0],
                    JsonRpcResponse::Result(r) if r.id == crate::protocol::RequestId::Number(2)
                ));
            }
            other => panic!("expected a one-member batch, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn answerable_batch_is_dropped_when_every_member_was_cancelled() {
        let mut service = JsonRpcService::new(CancelsIds { cancel: vec![2, 3] })
            .protocol_versions(["2025-03-26"])
            .unwrap();
        let batch = JsonRpcMessage::Batch(vec![
            JsonRpcRequest::new(2, "ping"),
            JsonRpcRequest::new(3, "ping"),
        ]);
        assert!(
            service
                .call_message_answerable(batch)
                .await
                .unwrap()
                .is_none()
        );
    }
}
