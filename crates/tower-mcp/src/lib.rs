//! # tower-mcp
//!
//! Tower-native Model Context Protocol (MCP) implementation for Rust.
//!
//! This crate provides a composable, middleware-friendly approach to building
//! MCP servers and clients using the [Tower](https://docs.rs/tower) service abstraction.
//!
//! ## Philosophy
//!
//! Unlike framework-style MCP implementations, tower-mcp treats MCP as just another
//! protocol that can be served through Tower's `Service` trait. This means:
//!
//! - Standard tower middleware (tracing, metrics, rate limiting, auth) just works
//! - Same service can be exposed over multiple transports (stdio, HTTP, WebSocket)
//! - Easy integration with existing tower-based applications (axum, tonic, etc.)
//!
//! ## Familiar to axum Users
//!
//! If you've used [axum](https://docs.rs/axum), tower-mcp's API will feel familiar.
//! We've adopted axum's patterns for a consistent Rust web ecosystem experience:
//!
//! - **Extractor pattern**: Tool handlers use extractors like [`extract::State<T>`],
//!   [`extract::Json<T>`], and [`extract::Context`] - just like axum's request extractors
//! - **Router composition**: [`McpRouter::merge()`] and [`McpRouter::nest()`] work like
//!   axum's router methods for combining routers
//! - **Per-route middleware**: Apply Tower layers to individual tools, resources, or
//!   prompts via `.layer()` on builders
//! - **Builder pattern**: Fluent builders for tools, resources, and prompts
//!
//! ```rust
//! use std::sync::Arc;
//! use tower_mcp::{ToolBuilder, CallToolResult};
//! use tower_mcp::extract::{State, Json, Context};
//! use schemars::JsonSchema;
//! use serde::Deserialize;
//!
//! #[derive(Clone)]
//! struct AppState { db_url: String }
//!
//! #[derive(Deserialize, JsonSchema)]
//! struct SearchInput { query: String }
//!
//! // Looks just like an axum handler!
//! let tool = ToolBuilder::new("search")
//!     .title("Search Database")
//!     .description("Search the database")
//!     .extractor_handler(
//!         Arc::new(AppState { db_url: "postgres://...".into() }),
//!         |State(app): State<Arc<AppState>>,
//!          ctx: Context,
//!          Json(input): Json<SearchInput>| async move {
//!             ctx.report_progress(0.5, Some(1.0), Some("Searching...")).await;
//!             Ok(CallToolResult::text(format!("Found results for: {}", input.query)))
//!         },
//!     )
//!     .build();
//! ```
//!
//! ## Quick Start: Server
//!
//! Build an MCP server with tools, resources, and prompts:
//!
//! ```rust,no_run
//! use tower_mcp::{BoxError, McpRouter, ToolBuilder, CallToolResult, StdioTransport};
//! use schemars::JsonSchema;
//! use serde::Deserialize;
//!
//! #[derive(Debug, Deserialize, JsonSchema)]
//! struct GreetInput {
//!     name: String,
//! }
//!
//! #[tokio::main]
//! async fn main() -> Result<(), BoxError> {
//!     // Define a tool
//!     let greet = ToolBuilder::new("greet")
//!         .title("Greet")
//!         .description("Greet someone by name")
//!         .handler(|input: GreetInput| async move {
//!             Ok(CallToolResult::text(format!("Hello, {}!", input.name)))
//!         })
//!         .build();
//!
//!     // Create router and run over stdio
//!     let router = McpRouter::new()
//!         .server_info("my-server", "1.0.0")
//!         .tool(greet);
//!
//!     StdioTransport::new(router).run().await?;
//!     Ok(())
//! }
//! ```
//!
//! ## Quick Start: Client
//!
//! Connect to an MCP server and call tools:
//!
//! ```rust,no_run
//! use tower_mcp::BoxError;
//! use tower_mcp::client::{McpClient, StdioClientTransport};
//!
//! #[tokio::main]
//! async fn main() -> Result<(), BoxError> {
//!     // Connect to server
//!     let transport = StdioClientTransport::spawn("my-mcp-server", &[]).await?;
//!     let client = McpClient::connect(transport).await?;
//!
//!     // Initialize and list tools
//!     client.initialize("my-client", "1.0.0").await?;
//!     let tools = client.list_tools().await?;
//!
//!     // Call a tool
//!     let result = client.call_tool("greet", serde_json::json!({"name": "World"})).await?;
//!     println!("{:?}", result);
//!
//!     Ok(())
//! }
//! ```
//!
//! ## Key Types
//!
//! ### Server
//! - [`McpRouter`] - Routes MCP requests to tools, resources, and prompts
//! - [`ToolBuilder`] - Builder for defining tools with type-safe handlers
//! - [`ResourceBuilder`] - Builder for defining resources
//! - [`PromptBuilder`] - Builder for defining prompts
//! - [`StdioTransport`] - Stdio transport for CLI servers
//! - [`McpAppResourceBuilder`] - Typed `ui://` resources for MCP Apps (requires `mcp-apps`)
//! - [`SkillSet`] - Agent Skills served through the Skills extension (requires `skills`)
//!
//! ### Client
//! - [`McpClient`] - Client for connecting to MCP servers
//! - [`StdioClientTransport`] - Spawn and connect to server subprocesses
//!
//! ### Protocol
//! - [`CallToolResult`] - Tool execution result with content
//! - [`ReadResourceResult`] - Resource read result
//! - [`GetPromptResult`] - Prompt expansion result
//! - [`Content`] - Text, image, audio, or resource content
//! - [`TraceContext`] - W3C `traceparent` and `tracestate` read from request `_meta` (SEP-414)
//!
//! ### Released 2026-07-28 protocol (requires `protocol-2026-07-28`)
//! - [`stateless::StatelessRequestMeta`] - Per-request `_meta` carrying protocol version,
//!   client identity, and client capabilities for sessionless 2026-07-28 requests
//! - [`RequestOutcome`] and [`InputRequiredResult`] - SEP-2322 Multi Round-Trip Request results
//! - [`RequestStateCodec`] - Expiring, integrity-protected continuation state
//! - `McpClient::discover` - Sessionless client discovery with per-request metadata,
//!   runtime version selection, SEP-2243 headers, and bounded MRTR auto-driving
//! - `McpClient::listen_subscriptions` - Long-lived, correlated notification streams with
//!   typed acknowledgments and transport-specific cancellation
//!
//! ## Feature Flags
//!
//! - `full` - Enable all optional features
//! - `http` - HTTP/SSE transport for web servers (adds axum, hyper)
//! - `websocket` - WebSocket transport for bidirectional communication
//! - `childproc` - Child process transport for subprocess management
//! - `oauth` - OAuth 2.1 resource server support (JWT validation, metadata endpoint; requires `http`)
//! - `jwks` - JWKS endpoint fetching for remote key sets (requires `oauth`)
//! - `testing` - Test utilities for MCP servers: `TestClient`, and contract suites for custom `TaskStore`, `SessionStore`, and `EventStore` implementations
//! - `dynamic-tools` - Runtime registration/deregistration of tools, prompts, and resources via
//!   [`DynamicToolRegistry`], [`DynamicPromptRegistry`], [`DynamicResourceRegistry`],
//!   [`DynamicResourceTemplateRegistry`]
//! - `proxy` - Multi-server aggregation proxy ([`McpProxy`](proxy::McpProxy))
//! - `http-client` - HTTP client transport for connecting to remote MCP servers
//! - `oauth-client` - OAuth client support: authorization code with PKCE,
//!   registration, refresh and scope escalation; client credentials; discovery;
//!   and custom token providers (requires `http-client`)
//! - `macros` - Optional proc macros (`#[tool_fn]`, `#[prompt_fn]`, `#[resource_fn]`, `#[resource_template_fn]`)
//! - `mcp-apps` - Typed server support for the stable MCP Apps extension. Runtime
//!   advertisement remains explicit through [`McpRouter::with_mcp_apps`].
//! - `skills` - The Skills extension (SEP-2640): `skills::SkillSet` loads Agent
//!   Skills from disk or memory and `McpRouter::skills` serves them as `skill://`
//!   resources with `skills/list`, `skills/get`, and `resources/directory/read`. The
//!   client side verifies skill files against their digests with
//!   `McpClient::read_verified_skill_file`.
//! - `schema-validation` - Validate tool arguments against `inputSchema` and
//!   `structuredContent` against `outputSchema` at call time, on by default for every
//!   tool once compiled (opt out per tool with `ToolBuilder::skip_input_validation` and
//!   `ToolBuilder::skip_output_validation`). See [`guides::schema_validation`].
//! - `protocol-2026-07-28` - Compile the released 2026-07-28 implementation.
//!   Use [`ProtocolSupport`] to select enabled versions at runtime. Enables
//!   version-gated sessionless dispatch, `server/discover` RPC, per-request `_meta` via
//!   [`stateless::StatelessRequestMeta`], `subscriptions/listen`, SEP-2322 MRTR handlers,
//!   and the discover-based [`McpClient`] path.
//! - `stateless` - Compatibility alias for the former 2026 protocol feature name.
//!
//! For complete server and client setup, registration and persistence policy,
//! and a production checklist, see the
//! [`guides::oauth`].
//!
//! ## Task-oriented Guides
//!
//! - [`guides::client`]:
//!   transport selection, lifecycle, callbacks, requests, caching, retries, and shutdown.
//! - [`guides::deployment`]:
//!   mounting, reverse proxies, origin/host validation, sessions, scaling, timeouts,
//!   middleware order, health, and graceful shutdown.
//! - [`guides::protocol_versions`]:
//!   compile-time availability, runtime allowlists, lifecycle differences,
//!   interoperability, and upgrades.
//! - [`guides::schema_validation`]:
//!   validating tool arguments and structured output, deriving output schemas,
//!   the error format, and opting out (requires `schema-validation`).
//! - [`guides::local_runtime`]:
//!   handlers backed by `!Send` state such as an embedded interpreter, a
//!   channel to a `LocalSet` task, cancellation, and reloading a set of tools
//!   at once (requires `dynamic-tools` and `schema-validation`).
//! - [`guides::tracing`]:
//!   sending and reading W3C trace context (SEP-414), and linking it to
//!   OpenTelemetry with `tracing-opentelemetry`.
//! - [`guides`]: OAuth, MCP Apps, and the complete task-oriented guide index.
//! - [Examples index](https://github.com/joshrotenberg/tower-mcp/blob/main/examples/README.md):
//!   runnable server, client, transport, middleware, OAuth, and extension patterns.
//!
//! ## Module Overviews
//!
//! Several modules carry an overview of their own alongside the item docs:
//!
//! - [`client`]: connecting, choosing between the two session lifecycles, and
//!   the common requests.
//! - [`async_task`]: task lifecycle, the [`TaskStore`] contract, input
//!   requests and resumption (SEP-2663).
//! - [`auth`]: header-credential authentication for HTTP servers; see
//!   [`oauth`] for OAuth 2.1 resource-server behavior.
//! - [`transport::stdio`]: protocol lifecycles, request concurrency, and
//!   server notifications over a line-delimited stream.
//!
//! ## Middleware Placement Guide
//!
//! tower-mcp supports Tower middleware at multiple levels. Choose based on scope:
//!
//! | Level | Method | Scope | Use Cases |
//! |-------|--------|-------|-----------|
//! | **Transport** | `StdioTransport::layer()`, `HttpTransport::layer()` | All MCP requests | Global timeout, rate limit, metrics |
//! | **axum** | `.into_router().layer()` | HTTP layer only | CORS, compression, request logging |
//! | **Per-tool** | `ToolBuilder::...layer()` | Single tool | Tool-specific timeout, concurrency |
//! | **Per-resource** | `ResourceBuilder::...layer()` | Single resource | Caching, read timeout |
//! | **Per-prompt** | `PromptBuilder::...layer()` | Single prompt | Generation timeout |
//!
//! ### Decision Tree
//!
//! ```text
//! Where should my middleware go?
//! │
//! ├─ Affects ALL MCP requests?
//! │  └─ Yes → Transport: StdioTransport::layer(), HttpTransport::layer(), or WebSocketTransport::layer()
//! │
//! ├─ HTTP-specific (CORS, compression, headers)?
//! │  └─ Yes → axum: transport.into_router().layer(...)
//! │
//! ├─ Only one specific tool?
//! │  └─ Yes → Per-tool: ToolBuilder::...handler(...).layer(...)
//! │
//! ├─ Only one specific resource?
//! │  └─ Yes → Per-resource: ResourceBuilder::...handler(...).layer(...)
//! │
//! └─ Only one specific prompt?
//!    └─ Yes → Per-prompt: PromptBuilder::...handler(...).layer(...)
//! ```
//!
//! ### Example: Layered Timeouts
//!
//! ```rust,ignore
//! use std::time::Duration;
//! use tower::timeout::TimeoutLayer;
//! use tower_mcp::{McpRouter, ToolBuilder, CallToolResult, HttpTransport};
//! use schemars::JsonSchema;
//! use serde::Deserialize;
//!
//! #[derive(Debug, Deserialize, JsonSchema)]
//! struct SearchInput { query: String }
//!
//! // This tool gets a longer timeout than the global default
//! let slow_search = ToolBuilder::new("slow_search")
//!     .description("Thorough search (may take a while)")
//!     .handler(|input: SearchInput| async move {
//!         // ... slow operation ...
//!         Ok(CallToolResult::text("results"))
//!     })
//!     .layer(TimeoutLayer::new(Duration::from_secs(60)))  // 60s for this tool
//!     .build();
//!
//! let router = McpRouter::new()
//!     .server_info("example", "1.0.0")
//!     .tool(slow_search);
//!
//! // Global 30s timeout for all OTHER requests
//! let transport = HttpTransport::new(router)
//!     .layer(TimeoutLayer::new(Duration::from_secs(30)));
//! ```
//!
//! In this example:
//! - `slow_search` tool has a 60-second timeout (per-tool layer)
//! - All other MCP requests have a 30-second timeout (transport layer)
//! - The per-tool layer is **inner** to the transport layer
//!
//! ### Layer Ordering
//!
//! Layers wrap from outside in. The first layer added is the outermost:
//!
//! ```text
//! Request → [Transport Layer] → [Per-tool Layer] → Handler → Response
//! ```
//!
//! For per-tool/resource/prompt, chained `.layer()` calls also wrap outside-in:
//!
//! ```rust,ignore
//! ToolBuilder::new("api")
//!     .handler(...)
//!     .layer(TimeoutLayer::new(...))      // Outer: timeout checked first
//!     .layer(ConcurrencyLimitLayer::new(5)) // Inner: concurrency after timeout
//!     .build()
//! ```
//!
//! ### Full Example
//!
//! See [`examples/tool_middleware.rs`](https://github.com/joshrotenberg/tower-mcp/blob/main/examples/tool_middleware.rs)
//! for a complete example demonstrating:
//! - Different timeouts per tool
//! - Concurrency limiting for expensive operations
//! - Multiple layers combined on a single tool
//!
//! ## Advanced Features
//!
//! ### Sampling (LLM Requests)
//!
//! Tools can request LLM completions from the client via [`RequestContext::sample()`].
//! This enables AI-assisted tools like "suggest a query" or "analyze results":
//!
//! ```rust,ignore
//! use tower_mcp::{ToolBuilder, CallToolResult, CreateMessageParams, SamplingMessage};
//! use tower_mcp::extract::Context;
//!
//! let tool = ToolBuilder::new("suggest")
//!     .description("Get AI suggestions")
//!     .extractor_handler(|ctx: Context| async move {
//!         if !ctx.can_sample() {
//!             return Ok(CallToolResult::error("Sampling not available"));
//!         }
//!
//!         let params = CreateMessageParams::new()
//!             .message(SamplingMessage::user("Suggest 3 search queries for: rust async"))
//!             .max_tokens(200);
//!
//!         let result = ctx.sample(params).await?;
//!         let text = result.first_text().unwrap_or("No response");
//!         Ok(CallToolResult::text(text))
//!     })
//!     .build();
//! ```
//!
//! ### Elicitation (User Input)
//!
//! Tools can request user input via forms using [`RequestContext::elicit_form()`]
//! or the convenience method [`RequestContext::confirm()`]:
//!
//! ```rust,ignore
//! use tower_mcp::{ToolBuilder, CallToolResult};
//! use tower_mcp::extract::Context;
//!
//! // Simple confirmation dialog
//! let delete_tool = ToolBuilder::new("delete")
//!     .description("Delete a file")
//!     .extractor_handler(|ctx: Context| async move {
//!         if !ctx.confirm("Are you sure you want to delete this file?").await? {
//!             return Ok(CallToolResult::text("Cancelled"));
//!         }
//!         // ... perform deletion ...
//!         Ok(CallToolResult::text("Deleted"))
//!     })
//!     .build();
//! ```
//!
//! For complex forms, use [`ElicitFormSchema`] to define multiple fields.
//!
//! ### Progress Notifications
//!
//! Long-running tools can report progress via [`RequestContext::report_progress()`]:
//!
//! ```rust,ignore
//! use tower_mcp::{ToolBuilder, CallToolResult};
//! use tower_mcp::extract::Context;
//!
//! let process_tool = ToolBuilder::new("process")
//!     .description("Process items")
//!     .extractor_handler(|ctx: Context| async move {
//!         let items = vec!["a", "b", "c", "d", "e"];
//!         let total = items.len() as f64;
//!
//!         for (i, item) in items.iter().enumerate() {
//!             ctx.report_progress(i as f64, Some(total), Some(&format!("Processing {}", item))).await;
//!             // ... process item ...
//!         }
//!
//!         Ok(CallToolResult::text("Done"))
//!     })
//!     .build();
//! ```
//!
//! ### Stateless Mode (2026-07-28, requires `protocol-2026-07-28` + `http`)
//!
//! The `protocol-2026-07-28` feature enables the released 2026-07-28 MCP
//! protocol. In this mode the initialize/initialized handshake
//! is replaced by two new RPCs:
//!
//! - **`server/discover`** -- stateless capability discovery. Clients that send requests with
//!   `MCP-Protocol-Version: 2026-07-28` (SEP-2243 header) can call `server/discover` instead
//!   of `initialize` to learn what the server supports without establishing a session.
//! - **`subscriptions/listen`** -- client-initiated SSE subscription. A POST of a
//!   `subscriptions/listen` request with `MCP-Protocol-Version: 2026-07-28` opens a
//!   server-push stream that is not tied to any session, allowing stateless clients to
//!   receive notifications. [`McpClient::listen_subscriptions`] returns a handle that
//!   exposes the accepted filter and subscription ID; dropping or cancelling the handle
//!   closes only that request's response stream.
//!
//! Per-request client identity and capabilities ride in each request's `_meta` object via
//! [`stateless::StatelessRequestMeta`] rather than being negotiated once at session open.
//! The `MCP-Protocol-Version` header value is the version gate: requests carrying exactly
//! `2026-07-28` route through the stateless path; older requests continue through the
//! session-based path unchanged.
//!
//! ```rust,ignore
//! use tower_mcp::{McpRouter, HttpTransport};
//! use tower_mcp::stateless::StatelessConfig;
//!
//! let router = McpRouter::new().server_info("my-server", "1.0.0");
//!
//! // Enable stateless mode alongside the session-based path.
//! let transport = HttpTransport::new(router)
//!     .stateless(StatelessConfig::new());
//! ```
//!
//! The 2026-07-28 implementation is compiled in by the
//! `protocol-2026-07-28` Cargo feature and enabled by default once compiled.
//! Use [`ProtocolSupport`] to narrow the versions enabled by an individual
//! client or transport at runtime.
//!
//! ### Router Composition
//!
//! Combine multiple routers using [`McpRouter::merge()`] or [`McpRouter::nest()`]:
//!
//! ```rust,ignore
//! use tower_mcp::McpRouter;
//!
//! // Create domain-specific routers
//! let db_router = McpRouter::new()
//!     .tool(query_tool)
//!     .tool(insert_tool);
//!
//! let api_router = McpRouter::new()
//!     .tool(fetch_tool);
//!
//! // Nest with prefixes: tools become "db.query", "db.insert", "api.fetch"
//! let combined = McpRouter::new()
//!     .server_info("combined", "1.0")
//!     .nest("db", db_router)
//!     .nest("api", api_router);
//!
//! // Or merge without prefixes
//! let merged = McpRouter::new()
//!     .merge(db_router)
//!     .merge(api_router);
//! ```
//!
//! ### Multi-Server Proxy
//!
//! Aggregate multiple backend MCP servers behind a single endpoint using
//! [`McpProxy`](proxy::McpProxy) (requires the `proxy` feature):
//!
//! ```rust,ignore
//! use tower_mcp::proxy::McpProxy;
//! use tower_mcp::client::StdioClientTransport;
//!
//! let proxy = McpProxy::builder("my-proxy", "1.0.0")
//!     .backend("db", StdioClientTransport::spawn("db-server", &[]).await?)
//!     .await
//!     .backend("fs", StdioClientTransport::spawn("fs-server", &[]).await?)
//!     .await
//!     .build()
//!     .await?;
//!
//! // Tools become `db_query`, `fs_read`, etc.
//! // Serve over any transport -- stdio, HTTP, WebSocket.
//! GenericStdioTransport::new(proxy).run().await?;
//! ```
//!
//! The proxy supports per-backend Tower middleware, notification forwarding,
//! health checks, and request coalescing. See the [`proxy`] module for details.
//!
//! ## Production Deployment
//!
//! See the [`deployment`] module for load balancer patterns, session
//! affinity, horizontal scaling with the [`session_store`] and
//! [`event_store`] traits, reverse proxy configuration (nginx, Caddy,
//! Traefik), observability, and sidecar deployments.
//!
//! ## MCP Specification
//!
//! Every build implements the MCP 2025-11-25, 2025-06-18, and 2025-03-26
//! session protocols; the `protocol-2026-07-28` feature adds the released 2026-07-28
//! specification, enabled by default once compiled:
//! <https://modelcontextprotocol.io/specification/2026-07-28>
//!
//! Enable it with `protocol-2026-07-28`; the legacy `stateless` feature name
//! remains a compatibility alias. Major final-version work includes:
//! - [SEP-2322](https://github.com/modelcontextprotocol/modelcontextprotocol/issues/2322) --
//!   Multi Round-Trip Requests
//! - [SEP-2567](https://github.com/modelcontextprotocol/modelcontextprotocol/issues/2567) --
//!   `subscriptions/listen` SSE endpoint
//! - [SEP-2575](https://github.com/modelcontextprotocol/modelcontextprotocol/issues/2575) --
//!   stateless session model, `server/discover`, per-request `_meta`
//! - [SEP-2243](https://github.com/modelcontextprotocol/modelcontextprotocol/issues/2243) --
//!   strict HTTP headers (`Mcp-Method`, `Mcp-Name`, `MCP-Protocol-Version`)
//!
//! ## Deprecated by the specification
//!
//! `2026-07-28` introduced a [feature lifecycle
//! policy](https://modelcontextprotocol.io/community/feature-lifecycle)
//! (SEP-2596) and a [registry of what is on its way
//! out](https://modelcontextprotocol.io/specification/2026-07-28/deprecated).
//! These are Deprecated, meaning still part of the specification and still
//! served here, but new code should not adopt them:
//!
//! | Feature | SEP | Earliest removal | Migration |
//! |---|---|---|---|
//! | Roots | SEP-2577 | 2027-07-28 | tool parameters, resource URIs, or server configuration |
//! | Sampling | SEP-2577 | 2027-07-28 | integrate with an LLM provider's API directly |
//! | Logging | SEP-2577 | 2027-07-28 | `stderr` for stdio; OpenTelemetry for observability |
//! | Dynamic Client Registration | PR #2858 | 2027-07-28 | Client ID Metadata Documents, which this crate already prefers |
//! | `includeContext: "thisServer"` / `"allServers"` | SEP-2596 | follows Sampling | omit, or use `"none"` |
//! | HTTP+SSE transport | SEP-2596 | three months after SEP-2596 is Final | Streamable HTTP |
//!
//! "Earliest removal" is when a feature becomes *eligible* for removal from
//! the specification, which is the first revision released on or after that
//! date. Removal there does not oblige this crate to drop anything; that
//! follows this crate's own release policy. Nothing here is scheduled for
//! removal today.

// Every public item here is documented, and this is what keeps it that way.
// CI runs clippy with `-D warnings`, so this is a failure there; `warn`
// rather than `deny` leaves a local build usable mid-edit.
#![warn(missing_docs)]

#[cfg(feature = "mcp-apps")]
pub mod apps;
mod ascii;
pub mod async_task;
pub mod auth;
pub mod client;
pub mod context;
#[cfg(feature = "http")]
pub mod deployment;
pub mod error;
#[cfg(any(feature = "http", feature = "websocket"))]
pub mod event_store;
pub mod extension;
pub mod extract;
pub mod filter;
mod framing;
pub mod guides;
#[cfg(any(feature = "http", feature = "http-client"))]
mod header_annotations;
pub mod inspection;
pub mod jsonrpc;
pub mod middleware;
#[cfg(feature = "stateless")]
pub mod mrtr;
#[cfg(feature = "oauth")]
pub mod oauth;
#[cfg(any(feature = "oauth-client", feature = "jwks"))]
mod oauth_http_body;
pub mod prompt;
pub mod protocol;
mod protocol_support;
pub use protocol_support::{
    COMPILED_PROTOCOL_VERSIONS, ProtocolSupport, ProtocolSupportError, is_protocol_version_compiled,
};
#[cfg(feature = "proxy")]
pub mod proxy;
#[cfg(feature = "dynamic-tools")]
pub mod registry;
pub mod resource;
pub mod router;
pub mod session;
#[cfg(any(feature = "http", feature = "websocket"))]
pub mod session_store;
#[cfg(feature = "skills")]
pub mod skills;
#[cfg(feature = "stateless")]
pub mod stateless;
mod task_execution;
pub mod tasks;
#[cfg(feature = "testing")]
pub mod testing;
pub mod tool;
pub mod trace_context;
pub mod tracing_layer;
pub mod transport;

// Re-export proc macros when the `macros` feature is enabled
#[cfg(feature = "macros")]
pub use tower_mcp_macros::prompt_fn;
#[cfg(feature = "macros")]
pub use tower_mcp_macros::resource_fn;
#[cfg(feature = "macros")]
pub use tower_mcp_macros::resource_template_fn;
#[cfg(feature = "macros")]
pub use tower_mcp_macros::tool_fn;

/// Re-export of the [`schemars`] crate.
///
/// Tool input types passed via [`extract::Json`] derive `schemars::JsonSchema`,
/// and the derived impl must come from the same `schemars` major version that
/// tower-mcp uses. Depending on `schemars` through this re-export
/// (`tower_mcp::schemars`) keeps the versions aligned and avoids the opaque
/// `ExtractorHandler` trait-bound errors that a version skew produces.
pub use schemars;

// Re-exports
#[cfg(feature = "mcp-apps")]
pub use apps::{
    MCP_APP_HTML_MIME_TYPE, MCP_APPS_EXTENSION_ID, McpAppDomain, McpAppError, McpAppHtml,
    McpAppResourceBuilder, McpAppUri, McpAppsCapabilitySettings, McpUiPermissions,
    McpUiResourceCsp, McpUiResourceMeta, McpUiToolMeta, McpUiToolVisibility, mcp_app_tool_result,
    mcp_apps_extension,
};
pub use async_task::{
    MemoryTaskStore, MemoryTaskStoreConfig, Task, TaskPresence, TaskRetentionLimitKind,
    TaskRetentionLimits, TaskStore, TaskStoreUsage,
};
pub use client::{
    ChannelTransport, ClientHandler, ClientTransport, McpClient, McpClientBuilder,
    NotificationHandler, ReconnectingClient, StdioClientTransport, ToolCallContext,
    ToolCallDecision, ToolCallPolicy,
};
#[cfg(feature = "http-client")]
pub use client::{HttpClientConfig, HttpClientTransport, HttpStatusDetails};
#[cfg(feature = "oauth-client")]
pub use client::{
    MemoryOAuthAuthorizationStateStore, MemoryOAuthClientRegistrationStore, MemoryOAuthTokenStore,
    OAuthAddressPolicy, OAuthAddressResolver, OAuthApplicationType, OAuthAuthorizationAction,
    OAuthAuthorizationFlow, OAuthAuthorizationFlowBuilder, OAuthAuthorizationHandler,
    OAuthAuthorizationRequest, OAuthAuthorizationServerMetadata, OAuthAuthorizationStart,
    OAuthAuthorizationStateStore, OAuthClientAssertionRequest, OAuthClientAssertionSigner,
    OAuthClientCredentials, OAuthClientError, OAuthClientRegistration,
    OAuthClientRegistrationMethod, OAuthClientRegistrationOptions, OAuthClientRegistrationStore,
    OAuthDynamicClientRegistration, OAuthHttpBody, OAuthHttpClient, OAuthHttpMethod,
    OAuthHttpRequest, OAuthHttpResponse, OAuthPendingAuthorization, OAuthPendingAuthorizationState,
    OAuthRedirectPolicy, OAuthRefreshScopePolicy, OAuthScopeChallenge, OAuthScopeEscalationConfig,
    OAuthScopeEscalationHandler, OAuthScopeEscalationRequest, OAuthStoredToken, OAuthTokenBinding,
    OAuthTokenStore, ReqwestOAuthHttpClient, TokenProvider, discover_oauth_authorization_server,
    resolve_oauth_client_registration, resolve_oauth_client_registration_with_store,
};
pub use context::{
    ChannelClientRequester, ClientRequester, ClientRequesterHandle, Extensions,
    NotificationReceiver, NotificationSender, OutgoingRequest, OutgoingRequestReceiver,
    OutgoingRequestSender, RequestContext, RequestContextBuilder, ServerNotification,
    notification_channel, outgoing_request_channel,
};
#[cfg(feature = "skills")]
pub use skills::{SkillBuilder, SkillError, SkillSet};
// `JsonRpcError` is the type of `JsonRpcErrorResponse::error`, and every
// other JSON-RPC message type is re-exported here, so leaving it out meant a
// caller could build the response from the crate root but not name its one
// field. `ErrorCode` and `McpErrorCode` are its constructor arguments and
// come along for the same reason (#1258, same class as #1240).
pub use error::{
    BoxError, Delivery, Error, ErrorCode, JsonRpcError, McpErrorCode, Result, ResultExt, ToolError,
};
pub use extension::{ExtensionDeclaration, NegotiatedExtension, NegotiatedExtensions};
pub use filter::{
    CapabilityFilter, CapabilityFilterContext, CapabilityOperation, DenialBehavior, Filterable,
    PromptFilter, ResourceFilter, ResourceTemplateFilter, ToolFilter,
};
pub use jsonrpc::{JsonRpcLayer, JsonRpcService};
pub use middleware::{
    AuditLayer, AuditService, McpTracingLayer, McpTracingService, ToolCallLoggingLayer,
    ToolCallLoggingService,
};
#[cfg(feature = "stateless")]
pub use mrtr::{MrtrRequest, RequestStateCodec, RequestStateError};
pub use prompt::{BoxPromptService, McpPrompt, Prompt, PromptBuilder, PromptRequest};
#[allow(deprecated)]
pub use protocol::{
    BooleanSchema, CallToolParams, CallToolResult, CancelTaskParams, CancelledParams,
    ClientCapabilities, ClientTasksCancelCapability, ClientTasksCapability,
    ClientTasksElicitationCapability, ClientTasksElicitationCreateCapability,
    ClientTasksListCapability, ClientTasksRequestsCapability, ClientTasksSamplingCapability,
    ClientTasksSamplingCreateMessageCapability, CompleteParams, CompleteResult, Completion,
    CompletionArgument, CompletionContext, CompletionReference, CompletionsCapability, Content,
    ContentAnnotations, ContentRole, CreateMessageParams, CreateMessageResult, CreateTaskResult,
    ElicitAction, ElicitFieldValue, ElicitFinalUrlParams, ElicitFormParams, ElicitFormSchema,
    ElicitMode, ElicitRequestParams, ElicitResult, ElicitUrlMode, ElicitUrlParams,
    ElicitationCapability, ElicitationCompleteParams, ElicitationFormCapability,
    ElicitationUrlCapability, EmptyResult, GetPromptParams, GetPromptResult,
    GetPromptResultBuilder, GetTaskInfoParams, GetTaskResultParams, IconTheme, Implementation,
    IncludeContext, InitializeParams, InitializeResult, InputRequest, InputRequests,
    InputRequiredResult, InputResponse, InputResponses, IntegerSchema, JsonRpcErrorResponse,
    JsonRpcMessage, JsonRpcNotification, JsonRpcRequest, JsonRpcResponse, JsonRpcResponseMessage,
    JsonRpcResultResponse, ListPromptsParams, ListPromptsResult, ListResourceTemplatesParams,
    ListResourceTemplatesResult, ListResourcesParams, ListResourcesResult, ListRootsParams,
    ListRootsResult, ListTasksParams, ListTasksResult, ListToolsParams, ListToolsResult, LogLevel,
    LoggingCapability, LoggingMessageParams, McpNotification, McpRequest, McpResponse, ModelHint,
    ModelPreferences, MultiSelectEnumItems, MultiSelectEnumSchema, NotificationMeta, NumberSchema,
    PrimitiveSchemaDefinition, ProgressParams, ProgressToken, PromptArgument, PromptDefinition,
    PromptMessage, PromptReference, PromptRole, PromptsCapability, ReadResourceParams,
    ReadResourceResult, RequestId, RequestMeta, RequestOutcome, ResourceContent,
    ResourceDefinition, ResourceReference, ResourceTemplateDefinition, ResourcesCapability,
    ResultType, Root, RootsCapability, SamplingCapability, SamplingContent, SamplingContentOrArray,
    SamplingContextCapability, SamplingMessage, SamplingTool, SamplingToolsCapability,
    ServerCapabilities, SetLogLevelParams, SingleSelectEnumSchema, StringSchema,
    SubscribeResourceParams, SubscriptionFilter, SubscriptionsAcknowledgedParams,
    SubscriptionsListenParams, SubscriptionsListenResult, SubscriptionsListenResultMeta, TaskInfo,
    TaskObject, TaskRequestParams, TaskStatus, TaskStatusChangedParams, TaskStatusParams,
    TaskSupportMode, TasksCancelCapability, TasksCapability, TasksListCapability,
    TasksRequestsCapability, TasksToolsCallCapability, TasksToolsRequestsCapability,
    ToolAnnotations, ToolChoice, ToolDefinition, ToolExecution, ToolIcon, ToolsCapability,
    UnsubscribeResourceParams, UpdateTaskParams,
};
pub use protocol::{
    LegacyTitledEnumSchema, TitledEnumOption, TitledMultiSelectEnumItems,
    TitledMultiSelectEnumSchema, TitledSingleSelectEnumSchema,
};
pub use protocol::{RESULT_TYPE_TASK, TASKS_EXTENSION_ID};
#[cfg(feature = "dynamic-tools")]
pub use registry::{
    DynamicPromptRegistry, DynamicResourceRegistry, DynamicResourceTemplateRegistry,
    DynamicToolRegistry, RegistryChange,
};
pub use resource::{
    BoxResourceService, McpResource, Resource, ResourceBuilder, ResourceRequest, ResourceTemplate,
    ResourceTemplateBuilder,
};
pub use router::{
    McpRouter, MergeConflict, MergeConflictKind, MergeConflicts, PanicPolicy, RouterRequest,
    RouterResponse, TaskErrorContext, TaskErrorPolicy, TaskFailure, TaskOperation,
    ToolAnnotationsMap,
};
pub use session::{SessionPhase, SessionState};
pub use task_execution::LiveTaskExecutionHandle;
#[cfg(feature = "stateless")]
pub use tool::MrtrToolHandler;
pub use tool::{
    BoxToolService, GuardLayer, McpTool, NoParams, PendingInput, TaskContext, TaskOutcome,
    TaskPreparation, TaskResume, Tool, ToolBuilder, ToolHandler, ToolRequest,
};
#[cfg(feature = "schema-validation")]
pub use tool::{SchemaError, check_schema};
pub use trace_context::TraceContext;
pub use transport::{
    BidirectionalStdioTransport, CatchError, GenericStdioTransport, StdioPipes, StdioTransport,
    SyncStdioTransport,
};

#[cfg(feature = "stateless")]
pub use transport::subscriptions::{
    SubscriptionClose, SubscriptionCloseReason, SubscriptionObserver,
};

#[cfg(feature = "http")]
pub use transport::{HttpTransport, SessionHandle, SessionInfo};

#[cfg(all(feature = "http", feature = "stateless"))]
pub use transport::SubscriptionLimits;

#[cfg(feature = "websocket")]
pub use transport::WebSocketTransport;

#[cfg(any(feature = "http", feature = "websocket", feature = "unix"))]
pub use transport::McpBoxService;

#[cfg(all(unix, feature = "unix"))]
pub use transport::UnixSocketTransport;

#[cfg(feature = "childproc")]
pub use transport::{ChildProcessConnection, ChildProcessTransport};

#[cfg(feature = "oauth")]
pub use oauth::{ScopeEnforcementLayer, ScopeEnforcementService};

#[cfg(feature = "jwks")]
pub use oauth::{JwksError, JwksValidator, JwksValidatorBuilder};

#[cfg(feature = "testing")]
pub use testing::TestClient;
