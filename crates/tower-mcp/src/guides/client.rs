#![doc = r####"
# Client guide

This guide covers the choices an application makes when using tower-mcp as an
MCP client: transport, lifecycle, callbacks, caching, retries, and the common
request helpers. For protocol requirements, use the versioned MCP
specification rather than this guide:

- [2025-11-25 lifecycle](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle)
- [2025-11-25 transports](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports)
- [2026-07-28 versioning and compatibility](https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning)
- [2026-07-28 discovery](https://modelcontextprotocol.io/specification/2026-07-28/server/discover)

For authorization-code, client-credentials, and custom token-provider setup,
continue with the [OAuth authorization guide](crate::guides::oauth).

## Choose a transport

| Situation | Transport | Cargo feature | Notes |
|---|---|---|---|
| Your application launches a local MCP server | `StdioClientTransport` | none | The normal choice for CLI tools and editor-managed subprocesses. Keep protocol messages on stdout and server logs on stderr. |
| Your application connects to a remote Streamable HTTP endpoint | `HttpClientTransport` | `http-client` | Supports JSON and SSE responses, legacy sessions and resumption, final-protocol headers, and pluggable authentication. |
| The server is an [`McpRouter`](crate::McpRouter) in the same process | [`ChannelTransport`](crate::client::ChannelTransport) | none | No sockets or subprocesses. Used for tests, and for a co-located client such as a REPL or editor integration. |
| Your application connects to a server over WebSocket | `WebSocketClientTransport` | `websocket` | Speaks the same binding as the `WebSocketTransport` server: one duplex connection, version and bearer token negotiated through `Sec-WebSocket-Protocol`, and no session recovery. |
| You have an application-specific connection | implement [`ClientTransport`](crate::client::ClientTransport) | none | Useful for a custom framing or connection layer. |

Minimal dependencies for a remote client:

```toml
[dependencies]
tower-mcp = { version = "0.31", features = ["http-client"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
serde_json = "1"
```

## Connect and select a lifecycle

Connecting starts the background message loop; it does not perform MCP
lifecycle negotiation. Call exactly one lifecycle method before normal
operations:

| Protocol path | Builder default? | First MCP call |
|---|---:|---|
| `2025-11-25` / `2025-06-18` / `2025-03-26` | yes | `client.initialize(name, version)` |
| `2026-07-28` | no | `client.discover(name, version)` |

### Stable lifecycle over stdio

```rust,no_run
use tower_mcp::BoxError;
use tower_mcp::client::{McpClient, StdioClientTransport};

#[tokio::main]
async fn main() -> Result<(), BoxError> {
    let transport = StdioClientTransport::spawn("my-mcp-server", &[]).await?;
    let client = McpClient::connect(transport).await?;

    let initialized = client.initialize("my-client", env!("CARGO_PKG_VERSION")).await?;
    println!("connected to {}", initialized.server_info.name);

    let tools = client.list_all_tools().await?;
    println!("{} tools", tools.len());

    client.shutdown().await?;
    Ok(())
}
```

Use `spawn_command` when you need environment variables, a working directory,
or redirected process settings. `spawn_command` always pipes stdin and stdout,
but preserves your stderr configuration; call
[`StdioClientTransport::take_stderr`](crate::client::StdioClientTransport::take_stderr)
after requesting `Stdio::piped()` when your application needs to consume server
diagnostics itself. `spawn` is the compact convenience API and inherits stderr.

Closing the transport waits 5 seconds for the child to exit after its stdin
closes, then kills it, and dropping the transport kills the child too. Set the
wait with
[`StdioClientTransport::close_timeout`](crate::client::StdioClientTransport::close_timeout)
and read how the child exited with
[`exit_status`](crate::client::StdioClientTransport::exit_status). A kill
reaches only the child, so a server started through `npx` or a shell wrapper can
leave descendants running; on Unix, spawn it with `process_group(0)` and enable
[`process_group_shutdown`](crate::client::StdioClientTransport::process_group_shutdown)
to stop the whole group. On Windows, start it with
[`StdioClientTransport::spawn_command_in_job`](../../client/struct.StdioClientTransport.html#method.spawn_command_in_job),
which puts the launcher and everything it starts, such as the server behind
`npx.cmd`, in a Job Object. Closing the transport gives them one shared
`close_timeout` to exit and terminates the rest, and dropping it terminates them
at once. The method exists only on Windows, and its `creation_flags` argument
replaces any creation flags already set on the `Command`.

### Stable lifecycle over HTTP

```rust,no_run
use tower_mcp::BoxError;
use tower_mcp::client::{HttpClientTransport, McpClient};

#[tokio::main]
async fn main() -> Result<(), BoxError> {
    let transport = HttpClientTransport::new("https://mcp.example.com/mcp");
    let client = McpClient::connect(transport).await?;
    client.initialize("my-client", "1.0.0").await?;

    let result = client
        .call_tool_text("search", serde_json::json!({ "query": "tower" }))
        .await?;
    println!("{result}");

    client.shutdown().await?;
    Ok(())
}
```

For a static bearer token, API key, or basic credentials, configure the
`HttpClientTransport` before connecting. For token acquisition and refresh,
use a token provider from the [OAuth guide](crate::guides::oauth); avoid copying tokens
into custom headers yourself.

### Released 2026-07-28 lifecycle

Compile the implementation and select it independently at runtime:

```toml
tower-mcp = { version = "0.31", features = [
  "http-client",
  "protocol-2026-07-28",
] }
```

```rust,no_run
# #[cfg(feature = "protocol-2026-07-28")]
use tower_mcp::{BoxError, ProtocolSupport};
# #[cfg(feature = "protocol-2026-07-28")]
use tower_mcp::client::{HttpClientTransport, McpClient};

# #[cfg(feature = "protocol-2026-07-28")]
#[tokio::main]
async fn main() -> Result<(), BoxError> {
    let support = ProtocolSupport::try_new(["2026-07-28"])?;
    let client = McpClient::builder()
        .protocol_support(support)
        .connect_simple(HttpClientTransport::new("https://mcp.example.com/mcp"))
        .await?;

    let discovered = client.discover("my-client", "1.0.0").await?;
    println!("server supports {:?}", discovered.supported_versions);

    let tools = client.list_all_tools().await?;
    println!("{} tools", tools.len());

    client.shutdown().await?;
    Ok(())
}
# #[cfg(not(feature = "protocol-2026-07-28"))]
# fn main() {}
```

Do not call `initialize` on this path. `discover` selects a mutually supported
modern version, and the client then adds the required per-request `_meta` and
HTTP headers. See the [protocol-version guide](crate::guides::protocol_versions) for
stable-only, final-only, and dual-era policies.

## Handle callbacks and server requests

`connect_simple` (and `McpClient::connect`) uses the unit handler. It ignores
ordinary notifications and rejects server-initiated requests. Choose a richer
handler only when the host application is ready to honor the capability it
advertises.

For notification callbacks:

```rust,no_run
use tower_mcp::BoxError;
use tower_mcp::client::{
    McpClient, NotificationHandler, StdioClientTransport,
};

#[tokio::main]
async fn main() -> Result<(), BoxError> {
    let handler = NotificationHandler::with_log_forwarding()
        .on_progress(|progress| {
            eprintln!("{}", progress.message.as_deref().unwrap_or("working"));
        })
        .on_task_status_changed(|task| {
            eprintln!("task {} is {}", task.task_id, task.status);
        })
        .on_tools_changed(|| eprintln!("tool list changed"));

    let transport = StdioClientTransport::spawn("my-mcp-server", &[]).await?;
    let client = McpClient::connect_with_handler(transport, handler).await?;
    client.initialize("my-client", "1.0.0").await?;
    client.shutdown().await?;
    Ok(())
}
```

`on_task_status_changed` receives the legacy 2025-11-25 task shape;
`on_final_task_status_changed` receives the status-specific final Tasks
extension shape. Custom `ClientHandler` implementations can instead match the
corresponding `ServerNotification` variants directly.

Implement `ClientHandler` when the server may request roots, sampling, or
elicitation. Pair the implementation with the matching builder call:

- `with_roots(...)` declares roots and answers `roots/list` from the configured list.
- `with_sampling()` must be paired with `handle_create_message`.
- `with_elicitation()` must be paired with `handle_elicit` and a real consent UI.
  It declares form mode and keeps any mode that is already declared.

`handle_elicit` only receives the modes the client declared; any other
elicitation is refused before the handler runs. A client that declares nothing
receives none, so `McpClient::connect_with_handler` is not enough for a handler
that answers elicitations. To accept URL requests, declare them through
`with_capabilities(...)`. It replaces every capability set so far, so call it
before the other `with_*` methods. `with_elicitation()` then adds form mode;
leave it out to accept URL requests only:

```rust,no_run
use tower_mcp::client::McpClient;
use tower_mcp::protocol::{
    ClientCapabilities, ElicitationCapability, ElicitationUrlCapability,
};

let builder = McpClient::builder()
    .with_capabilities(ClientCapabilities {
        elicitation: Some(ElicitationCapability {
            url: Some(ElicitationUrlCapability::default()),
            ..ElicitationCapability::default()
        }),
        ..ClientCapabilities::default()
    })
    .with_elicitation();
```

An omitted `mode` selects form elicitation. For URL elicitation, the server
must send `"mode": "url"`. Upgrade older server implementations that omit it
before using URL elicitation with this client.

The [client handler example](https://github.com/joshrotenberg/tower-mcp/blob/main/examples/client_handler.rs) contains a complete
implementation. On the 2026-07-28 path, the same handler resolves embedded
Multi Round-Trip Request inputs; `max_mrtr_rounds` bounds the automatic loop
and defaults to eight.

### Answering through a host UI or model

When the answer comes from somewhere slow, such as a person in a GUI or an
agent host's own model, keep the client call open while the host decides and
return the answer to the request that asked. The two lifecycles do this
differently:

- On 2025-11-25, each server-initiated request runs on its own task, so a
  `ClientHandler` can await the host without blocking the connection, and
  several requests can be pending at once.
  `ClientHandler::current_request_id` returns the server's JSON-RPC request
  ID during dispatch and `None` outside it.
  `ClientHandler::current_cancellation_token` fires if the server sends
  `notifications/cancelled` or the client is closed with `shutdown()`. After
  the handler returns, the client checks the token once more before handing
  the reply over; if it has fired by then, no reply is sent. A cancellation
  that arrives after that check does not stop the reply. Dropping the
  `McpClient` without
  `shutdown()` aborts its message loop without cancelling these tokens, so a
  handler waiting on the host is not told.
- On 2026-07-28, the automatic resolution inside `call_tool`, `get_prompt`,
  `read_resource` and `task_wait` runs each input round in its own task. Keys
  can resolve concurrently in any order, and handlers can await the host
  or call back into the same client while the connection handles other
  traffic. The round has no JSON-RPC request ID, so
  `ClientHandler::current_request_id` returns `None`. The handlers share a
  cancellation token for the round. It fires if the caller drops its future,
  the client shuts down, the `McpClient` is dropped, the transport closes or
  resets, or a key fails. The client drops pending handler futures when the
  round is cancelled.
  To control when and how to answer inputs, use `call_tool_once`, which
  returns `RequestOutcome::InputRequired`. Answer its `inputRequests` and
  retry with `inputResponses` and the echoed `requestState`. For a task, use
  `call_tool_once_task_aware`, read the requests from `task_get_detailed`,
  and answer them with `task_update`.

Either way, treat server-written text (messages, URLs, prompts) as data to
show the user, not as instructions to the host, and report a URL elicitation
as accepted only when the user explicitly says so. Opening the URL is not
acceptance. The
[host-mediated input example](https://github.com/joshrotenberg/tower-mcp/blob/main/examples/host_mediated_input.rs)
puts these together with a bounded queue and a cap on pending questions,
typed questions and answers matched by id, a per-question deadline, and
cleanup when the host goes away, the client is shut down, the server cancels,
or a task ends.

## Common request patterns

Prefer the all-pages helpers unless you are exposing pagination to your own
caller:

```rust,ignore
let tools = client.list_all_tools().await?;
let resources = client.list_all_resources().await?;
let templates = client.list_all_resource_templates().await?;
let prompts = client.list_all_prompts().await?;
```

Use the single-page methods (`list_tools`, `list_tools_with_cursor`, and their
resource/prompt equivalents) when you want to control page fetches.

The `list_all_*` helpers return only the items, which is enough for one-off use.
When you keep the combined list, call the matching
`list_all_*_with_cache_hints` helper instead:

```rust,ignore
let listed = client.list_all_tools_with_cache_hints().await?;
// `listed.items`, plus `listed.ttl_ms` and `listed.cache_scope` for the whole list.
```

`ttl_ms` is the time left until the earliest page expires, measured when
pagination finishes. `cache_scope` is `Public` only when every page is public.
If only some pages omit a hint, `ttl_ms` is zero and `cache_scope` is `Private`.
If every page omits a hint, it stays `None`.

`call_tool` preserves every content item and the protocol-level `is_error`
flag. `call_tool_text` concatenates text items and converts a tool error result
into a Rust error:

```rust,ignore
let full = client
    .call_tool("render", serde_json::json!({ "format": "svg" }))
    .await?;

for item in &full.content {
    println!("{item:?}");
}

let text = client
    .call_tool_text("status", serde_json::json!({}))
    .await?;
```

`read_resource`, `get_prompt`, and `call_tool` automatically follow supported
2026-07-28 MRTR inputs through the configured handler. Their `*_once` variants
expose `RequestOutcome` when the application needs to own the retry and user
interaction. `call_tool` also waits for a final task result; use
`call_tool_once_task_aware` or the task methods when you need direct lifecycle
control.

## Tool-call policy

Install a [`ToolCallPolicy`](crate::client::ToolCallPolicy) with
[`McpClientBuilder::tool_call_policy`](crate::client::McpClientBuilder::tool_call_policy)
to apply application rules or await approval before sending a tool call. The
hook sees the exact MCP tool name, the full prepared parameters, the negotiated
protocol version if available, and the client's connection generation. The
task-augmentation flag describes the legacy wire field. Final-protocol calls
can create tasks even when the flag is false. An explicit `"task": null` also
leaves the flag false and remains in the prepared parameters sent on approval.

The hook covers all typed tool-call helpers and raw `request("tools/call", ...)`.
With a policy installed, the client locally rejects malformed tool-call
parameters, a non-null `task` on 2026-07-28, and `notify("tools/call", ...)`.
A policy denial returns
[`Error::ToolCallDenied`](crate::Error::ToolCallDenied) without sending that
attempt. The client checks every MRTR round, stale-schema retry, and eligible
replay after legacy reinitialization. If the legacy session expires before
dispatch, the client returns [`Error::SessionExpired`](crate::Error::SessionExpired)
or recovers and asks the policy again when recovery is enabled. A session reset
that changes the generation can instead invalidate the pending decision with
[`Error::ToolCallContextChanged`](crate::Error::ToolCallContextChanged).
When a session expires while a decision is pending, which of the two the caller
sees depends on whether recovery finished before the decision returned. In both
cases nothing was sent.

The generation tracks legacy session resets. The 2026-07-28 lifecycle is
sessionless. Tool-list changes, repeated `discover` or `initialize` calls
without a reset, and a different server behind the same final-protocol endpoint
leave pending decisions in effect. The caller owns the server and principal
identities, any remembered approvals, and any tracking of tool or server
changes that affect its policy.

HTTP redirects that preserve the request (307 and 308) and OAuth challenge
resends happen below the hook. The transport re-delivers the request as part of
the same approved dispatch without another check. Direct
[`ClientTransport::send`](crate::client::ClientTransport::send) bypasses the hook.
Task lifecycle RPCs, other MCP methods, and server callbacks are outside the
tool-call policy.

This is a client-side control. Servers remain responsible for authorization
and sandboxing is a separate concern. Server tool annotations can inform what
an application displays, but they confer no authority and provide no guarantee
that a call is safe to replay.

Use [`ToolDefinition::is_read_only`](crate::ToolDefinition::is_read_only) and
the other annotation accessors to apply MCP defaults for omitted hints.

## Response caching

The built-in cache is consulted only after the 2026-07-28 lifecycle is active.
It covers `server/discover`, list operations, and `resources/read` according to
the server's `ttlMs` and `cacheScope` hints.

```rust,no_run
use std::time::Duration;
use tower_mcp::client::{ClientCacheConfig, McpClient};

let cache = ClientCacheConfig::default()
    .with_partition("tenant-42:user-7")
    .with_max_ttl(Duration::from_secs(60 * 60))
    .with_max_resource_entries(256);

let builder = McpClient::builder().response_cache(cache);
```

Important defaults and boundaries:

- caching is enabled, but a result with no `ttlMs` has a zero fallback TTL;
- server TTLs are capped at 24 hours by default;
- at most 512 distinct resource reads are retained by default;
- stale data is not served after a refresh error unless explicitly enabled;
- a cached result reports its remaining lifetime in `ttlMs` after the `max_ttl`
  cap, a stale result served after a refresh error reports zero, and a result
  without a server `ttlMs` still has none;
- private cache entries are isolated by the configured partition;
- list/resource change notifications invalidate matching entries;
- MRTR interim results and task polling are not cached.

Use a stable principal or tenant identifier as the private partition, not an
access token. Call `set_cache_partition` immediately when the authorization
context changes, or `clear_response_cache` when a broader reset is required.
Disable the cache for diagnostics with `disable_response_cache`.

## Retries and failure handling

tower-mcp retries only where the library can establish a safe boundary:

- a 404 on a legacy HTTP request carrying `Mcp-Session-Id`, or a JSON-RPC
  `-32005`, signals session expiry. The client repeats `initialize` and
  restores its GET listener. It retries a request once when the server
  explicitly rejected that request. If the GET listener reports expiry,
  callers still waiting for replies receive an error because their POSTs
  may already have executed. Call `disable_session_recovery` to manage
  recovery in the application. The 2026-07-28 protocol is sessionless.
- final version selection retries one recognized unsupported-version response
  with a mutually supported modern version;
- final tool calls refresh `tools/list` and retry once after a pre-execution
  stale-schema/header rejection;
- MRTR rounds are retries by protocol design and are bounded by
  `max_mrtr_rounds`.

There is no blanket network retry for tool calls. A connection failure may
occur after the server performed a side effect but before the response reached
the client. Add application-level retries only when the operation is known to
be idempotent or carries an application idempotency key. Apply an outer timeout
around user-facing operations and retain a separate absolute cap even when
progress notifications arrive.

A non-success HTTP status with no JSON-RPC error body, such as a 429 from a
rate limiter or a 502 or 503 from a gateway, fails only the request it
answered; the HTTP transport stays usable for the next one. Read the status and
any `Retry-After` header from the error with `HttpStatusDetails::from_error`
to decide whether and when to retry. Only a 404 or 410 closes the transport,
except that a 404 on a session request recovers the session instead.

A 401, 403 or 429 whose body is a JSON-RPC error reaches the caller as the
server's own error, with the status added to its `data`, so
`HttpStatusDetails::from_error` tells an authorization failure from an
ordinary in-band error with the same code. Its `www_authenticate` field holds
the `WWW-Authenticate` challenge when the server sent one. Server-provided
`data` is kept: an object gains `httpStatus` (and `retryAfter`,
`wwwAuthenticate`) where those keys are absent, and any other value moves
under `serverData`.

Use `is_connected` for a cheap transport-state check, but treat the result as
a snapshot. The next operation is the authoritative health signal.

## Shutdown and long-lived streams

Call `client.shutdown().await` when possible so the background transport task
can close cleanly. Dropping the client also closes its command channel, but
does not give the application a completion point.

For final-protocol notifications, keep the returned `SubscriptionHandle`, wait
for `acknowledged()`, and call `cancel()` when finished. Dropping the handle
requests best-effort cancellation; explicit cancellation confirms the stream
closed. The runnable flow is in
[`stateless_http_client.rs`](https://github.com/joshrotenberg/tower-mcp/blob/main/examples/stateless_http_client.rs).

## Runnable examples

```bash
# Stdio subprocess client
cargo run --example client_cli

# Stable Streamable HTTP client; start http_server in another terminal
cargo run --example http_server --features http
cargo run --example http_client --features http-client

# Callback and bidirectional request handling
cargo run --example client_handler

# Elicitation and sampling answered by a host UI or model, both lifecycles
cargo run --example host_mediated_input --features protocol-2026-07-28

# In-process 2026-07-28 server and client
cargo run --example stateless_http_client \
  --features "http,http-client,protocol-2026-07-28"
```

See the [examples index](https://github.com/joshrotenberg/tower-mcp/blob/main/examples/README.md)
for OAuth, task, subscription, and conformance clients.
"####]
