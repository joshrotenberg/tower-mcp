# Proposed engine changes

Changes to `crates/` that the bindings would benefit from. Nothing here has been
applied: the bindings never modify the engine. Each entry says what was seen,
how the bindings work around it, and the exact change proposed.

## BidirectionalStdioTransport: treat the handshake as an ordering barrier (from `py-conformance`)

**Seen.** `StdioTransport` holds its read loop for `initialize` and
`notifications/initialized` (`is_ordering_barrier`, `transport/stdio.rs`), so
input that is written in one go is served in order:

```
printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize",...}' \
  '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/call",...}' | server
```

`BidirectionalStdioTransport::run_with_streams` dispatches every request on a
spawned task as it is read and has no such barrier. With the same input the
request behind `initialize` races it and is answered
`-32600 Session not initialized. Only 'initialize' ...` (3 runs of 3 with a
10 ms and a 100 ms tool; `StdioTransport` served all 3 of 3).

**Workaround in the bindings.** `ServerSpec.stdioClientRequests` picks the
bidirectional transport only when asked; the Python package asks when a handler
uses `ctx.elicit`, `ctx.sample` or `ctx.list_roots`. A server that needs
client requests over stdio therefore still has the race for pipelined input.

**Proposed change.** In `BidirectionalStdioTransport::run_with_streams`, apply
the same rule as `StdioTransport`: when `is_ordering_barrier(line)` is true,
await that frame's dispatch (and write its response) before reading the next
frame, instead of `in_flight.spawn(...)`. No API change.

## Let a tool handler fail with a JSON-RPC error (from `py-conformance`)

**Seen.** `ToolCatchError` and `MrtrToolCatchError` (`tool/service.rs`) turn
every `Err` of a tool handler into `CallToolResult::error(err.to_string())`.
A binding handler that raises `McpError(-32001, "custom", data)` from a tool
therefore produces `isError: true` with the text
`JSON-RPC error: custom (code -32001): {...}`; the same exception from a
resource or prompt handler is the JSON-RPC error itself. Not needed for the
conformance suite (all scenarios pass). It matters for codes the spec defines
as protocol errors of `tools/call`, such as `-32042`
(URL elicitation required, 2025-11-25).

**Proposed change.** In both catch-error services, pass `Error::JsonRpc(_)`
through as the request's JSON-RPC error and keep converting every other error
to `isError`; or add a `ToolBuilder` opt-in (`.propagate_jsonrpc_errors()`)
if the current mapping must stay the default.

## Dynamic registries: advertise only what is asked for (from `node-binding`)

**Seen.** A router with the four dynamic registries attached
(`with_dynamic_tools/prompts/resources/resource_templates`, which is what
`ServerSpec.dynamic` does) answers `initialize` with `tools`, `resources` and
`prompts` capabilities even when the server only ever registers tools:
`{"tools":{"listChanged":true},"resources":{"subscribe":true,"listChanged":true},"prompts":{"listChanged":true},"logging":{}}`
against `{"tools":{"listChanged":true},"logging":{}}` for the same server
without `dynamic`. The official TypeScript SDK's `McpServer`, whose
registrations are always changeable, advertises a kind once something of that
kind is registered. A ported server that wants `tool.update()` / `remove()`
after connect therefore cannot answer `initialize` the way its original does.
Separately, what the spec lists statically cannot be unregistered or replaced
through a registry; the Node binding works around that by registering
everything through the registries before the transport starts.

**Proposed change.** Let each dynamic registry be attached without changing
the advertised capabilities until it holds an entry (or add a builder switch,
for example `.advertise_when_empty(false)`), so a binding can attach all four
and keep `initialize` equal to the static server's.

## Auth: require the claims `expected_issuer` and `expected_audience` name (from `auth`)

**Seen.** `JwtValidator::expected_issuer` and `JwksValidatorBuilder::expected_issuer`
call `Validation::set_issuer` but leave `iss` out of `required_spec_claims`, so
a correctly signed token with no `iss` claim is accepted by a validator
configured with an expected issuer. `JwksValidatorBuilder::expected_audience`
has the same gap for `aud` (`JwtValidator::expected_audience` does add `aud`).
`bindings/core/tests/auth.rs` shows both: with the bindings' own post-checks
removed, the "no issuer" case returns 200 for every key source and the
"no audience" case returns 200 for JWKS. `OAuthLayer` hides the audience case
(it checks `aud` itself) but not the issuer case.

**Proposed change.** In `expected_issuer` (both validators) insert `"iss"` into
`required_spec_claims`; in `JwksValidatorBuilder::expected_audience` insert
`"aud"`, as `JwtValidator::expected_audience` does. Worked around in
`bindings/core/src/auth.rs` (`JwtCheck::validate`).

## `HttpTransport::layer` replaces the previous layer (from `auth`)

**Seen.** `HttpTransport::layer` assigns a new factory that wraps the bare
router, so a second call discards the first layer without a word.
`into_oauth_router*` call `self.layer(ScopeEnforcementLayer)` internally, so
any layer the application installed before is dropped in OAuth mode. In the
bindings this silently removed `compat::UnknownToolLayer` as soon as auth was
on (test `other_transport_layers_survive`).

**Proposed change.** Compose: the new factory wraps the result of the previous
factory (`layer.layer(previous(router))`). Worked around by installing one
`tower_layer::Stack` in a single call and composing the OAuth router by hand
(`OAuthLayer` + `.oauth(metadata)` + `ScopeEnforcementLayer`) instead of
calling `into_oauth_router_at`.

## Auth pieces the bindings had to supply (from `auth`)

- **A bearer layer without resource metadata.** `OAuthLayer` needs a
  `ProtectedResourceMetadata`, always requires `aud == resource`, and reads
  only `Authorization: Bearer`. `AuthLayer` sends no `WWW-Authenticate`, does
  not put `TokenClaims` in the request (so nothing reaches handlers and
  sessions are not bound), and its `ApiKeyValidator`/`StaticBearerValidator`
  compare through a `HashSet` (not constant time) and name the caller by the
  first eight characters of the secret. Proposal: let `OAuthLayer` be built
  from a validator alone (no metadata: bare `Bearer` challenge, no audience
  rule) with a configurable header, and give the static validators
  constant-time comparison and a per-credential identity. The bindings' `Guard`
  (about 60 lines in `bindings/core/src/auth.rs`) covers `bearer`, `apiKey` and
  `jwt` modes until then, using the engine's validators, `ScopePolicy` and
  `OAuthError::www_authenticate`.
- **`JwtValidator::from_ed_pem`.** jsonwebtoken has it; the engine exposes RSA
  and EC only, so EdDSA works through JWKS but not `publicKeyPem`.
- **`JwksValidatorBuilder::algorithms`.** No way to narrow the accepted `alg`
  values for JWKS keys; the bindings check the token header first.
- **Other accepted audiences in `OAuthLayer`.** Identity providers that issue a
  fixed API identifier as `aud` (not the resource URL) cannot be used in
  `oauth` mode; an `OAuthLayer::accept_audience` would allow it.
- **Error body code.** `oauth::middleware` answers 401/403 with JSON-RPC code
  `-32001`, which `auth.rs` says SEP-2243 reclaimed for `HeaderMismatch` (it
  uses `-32007`). The bindings' `Guard` uses `-32007`; `oauth` mode therefore
  differs from the other modes in the body code.
- **Per-tool scope failures over HTTP.** `ScopeEnforcementLayer` answers a
  missing tool scope with a JSON-RPC error on HTTP 200. The MCP authorization
  spec asks for `403` with `WWW-Authenticate: Bearer error="insufficient_scope",
  scope="..."` so a client can step up; the transport would have to map this
  error to that response.


## Conventions of other frameworks that need the engine (from `py-compat`)

Servers ported from FastMCP and from the official Python SDK are compared with
their originals request by request. Four differences come from the engine, not
from the handlers. Three are worked around in `bindings/core/src/compat.rs`
(a tower layer around the router, off unless the spec asks); one cannot be.

- **`prompts/list` drops an empty `arguments`.** `PromptDefinition.arguments`
  is `skip_serializing_if = "Vec::is_empty"`, so a prompt without arguments is
  listed without the key. FastMCP and the SDK list `"arguments": []`, and a
  strict comparison of a ported server with its original fails on it (one
  request of 61 in the notes server used to prove the Python compatibility
  classes). A layer cannot fix it: the response is typed until the transport
  serialises it. Proposal: make the field `Option<Vec<PromptArgument>>`, or
  add a `PromptBuilder::list_empty_arguments()` opt-in. Not worked around.
- **Lists are sorted by name.** `tools/list`, `resources/list`,
  `resources/templates/list` and `prompts/list` sort (`router.rs`, the four
  `sort_by` calls); both frameworks list in registration order, and clients
  show tools in the order given. Proposal: a router option
  `.list_order(ListOrder::Registration)`. Worked around: `registrationOrder`
  re-sorts the typed result in the layer.
- **An unknown tool is `-32602`.** FastMCP and the SDK answer with a result
  marked `isError` (`Unknown tool: name`). Proposal: a router option for the
  answer to an unknown tool. Worked around: `unknownToolResult` rewrites the
  error by matching its code and message text, which breaks if the engine
  changes that text.
- **`capabilities.experimental` cannot be declared**, and the code of a
  handler's failure on `resources/read` / `prompts/get` cannot be chosen
  (mcp 1.x answers code `0`). Worked around in the same layer
  (`experimentalCapabilities`, `readErrorCode`); a builder method for the
  capability would remove the first.
- **`roots/list` is sent with `"params": {}`** through `request_raw`; the SDK
  sends no `params`. Harmless for clients, visible in a strict comparison of
  server-to-client requests. Proposal: omit `params` when the value is null.

## What the official TypeScript SDK's API needed from the engine (from `node-conformance`)

`@tower-mcp/server/sdk/*` and `/v2` serve the SDK's `McpServer` and low-level
`Server` on the engine, and a recorded session of the SDK replays against them
(`bindings/node/test/port-sample`). Five things are worked around outside the
engine.

- **A handler for a whole method.** The SDK's low-level `Server` answers
  `tools/list`, `tools/call`, `resources/*`, `prompts/*` and
  `completion/complete` with one handler per method, and its lists are
  computed per request. The router has no such hook. Worked around:
  `rawMethods` in the spec, a layer (`bindings/core/src/compat.rs`) that
  rewrites those requests into a call of one hidden tool and maps its
  `structuredContent` back into the typed response. Cost: a JSON round trip
  through the typed result (unknown fields survive only where the types have a
  catch-all), and pagination, subscriptions and `tools/call` validation are
  the handler's business. Proposal: `McpRouter::method_handler(method, service)`
  taking `(params: Value, RequestContext) -> Result<Value, JsonRpcError>`.
- **A JSON-RPC error from a tool** (the proposal above, "Let a tool handler
  fail with a JSON-RPC error"). Worked around the same way in both directions:
  the host returns a result marked in `_meta` (`io.tower-mcp/rpcError`) and
  the layer turns it into the error (`rpcErrors` / `toolRpcErrors`).
- **Capabilities of empty dynamic registries** (the proposal above). Worked
  around: `dynamicKinds` attaches only the registries that are wanted.
- **The response can overtake a notification on bidirectional stdio.**
  `BidirectionalStdioTransport` writes notifications from its select loop and
  each response from the request's own task, so a notification sent just
  before a handler returns can reach the client after the result (seen as a
  flaky "progress before the result" test). Worked around in the Node addon:
  an answer that follows a notification of the same call is delayed 2 ms.
  Proposal: write responses through the same queue as notifications.
- **The handshake barrier on bidirectional stdio** (the first proposal above).
  Worked around for Node and available to Python: `stdioHandshakeBarrier`,
  a pump in front of the transport (`bindings/core/src/stdio_gate.rs`) that
  holds stdin back after `initialize` until its response has been written.

Not worked around: `initialize` always writes `resources.subscribe` (the SDK
omits it when false), and `RequestContext` has no accessor for the
`Mcp-Session-Id` (the SDK's `extra.sessionId`; the binding returns the
engine's internal session key).

## Protocol 2024-11-05: negotiate it, or let a transport answer with it (from `port-js-c`)

**Seen.** `SUPPORTED_PROTOCOL_VERSIONS` is `2025-11-25`, `2025-06-18`, `2025-03-26`. A server
written for an SDK that only knows `2024-11-05` (for example
`@modelcontextprotocol/server-postgres` 0.6.2 on TypeScript SDK 1.0.1, still at 0.5 M
downloads a month) answers every `initialize` with `protocolVersion: "2024-11-05"`; the
engine answers a client that asks for `2024-11-05` with `2025-11-25`, and cannot be told to
do otherwise (`ProtocolSupport::try_new` refuses the version, and the stdio transports take
no allow-list at all).

**Workaround in the bindings.** `ServerSpec.handshakeVersions` (the Node SDK surface maps the
SDK's `supportedProtocolVersions` option to it): `CompatLayer` rewrites `protocolVersion` in
the `initialize` result to the requested version if listed, else the first listed. Only the
answer changes. The engine's session still holds the revision it picked itself, so over HTTP
a client that then sends `MCP-Protocol-Version: 2024-11-05` is judged by the engine's own
rules for that header, and revision-dependent behaviour (capability shapes, batch handling)
follows the engine's revision, not the advertised one.

**Proposed change.** Add `2024-11-05` (and `2024-10-07`) as negotiable legacy revisions, and
give `StdioTransport` / `BidirectionalStdioTransport` the `protocol_versions` allow-list the
HTTP transport has, so a ported server can serve exactly the versions its original did.

## Stdio transports: survive a pipe that the host runtime made non-blocking (from `port-js-a`)

**Seen.** Node switches a pipe to `O_NONBLOCK` when its code touches `process.stdin` or
`process.stdout` (chalk's colour detection does on import; the official sequential-thinking
server imports chalk). The flag belongs to the open file description, so the engine's
`tokio::io::stdin()` / `stdout()` see it: a read with nothing waiting fails with `WouldBlock`,
which the transport takes for the end of input (the server exits with status 0 before the first
request unless the client had already written it), and a write larger than what the pipe has room
for loses the rest (a 1 MiB tool result never arrives).

**Workaround in the bindings.** `bindings/core/src/stdio_gate.rs` (the pump in front of
`BidirectionalStdioTransport::run_with_streams`): on `WouldBlock` the reader waits with `poll(2)`
and reads on, and stdout is written by a thread of its own that waits for room the same way. Unix
only. `StdioTransport` and `BidirectionalStdioTransport::run()` (the spec without
`stdioHandshakeBarrier`) still have the fault. Test: `bindings/node/test/fixtures/stdio-nonblocking.mjs`.

**Proposed change.** Have the engine's stdio transports treat `WouldBlock` on stdin and stdout as
"not ready", not as an error or the end.

## Subscriptions kept by the server: any URI, and an update the engine does not filter (from `port-js-a`)

**Seen.** `resources/subscribe` is accepted only for a static resource in the router's own table
(`authorize_static_resource_subscription`), and `RequestContext::notify_resource_updated` /
`McpRouter::notify_resource_updated` deliver only for URIs in that subscription set
(`McpRouter::subscribe` is `pub(super)`). The TypeScript SDK leaves both to the server:
`setRequestHandler("resources/subscribe", ...)` gets any URI (the official everything server
subscribes to template URIs, the memory server keeps its own set) and `sendResourceUpdated` always
sends.

**Workaround in the bindings.** `rawMethods` may name `resources/subscribe` and
`resources/unsubscribe` (the handler answers; the engine keeps nothing), and the context operation
`notify_raw` writes the notification to stdout past the engine, between two lines of the transport
(`stdio_gate::notify`). Stdio and unix only: over HTTP such a server's updates still go through the
engine's filter and are dropped, and an injected notification can overtake one that is still queued
in the engine.

**Proposed change.** A public `McpRouter::subscribe` / `unsubscribe` (or a subscription hook that
can accept a URI the tables do not hold), and an unfiltered `ServerNotification` send on
`RequestContext`.

## A server that answers `initialize` with 2024-11-05 (from `port-py-c`)

**Seen.** Servers on mcp 1.x before 1.7 (chroma-mcp pins mcp 1.6.0) answer every `initialize` with
`2024-11-05`, the newest revision that SDK knew. The engine's `SUPPORTED_PROTOCOL_VERSIONS` starts at
`2025-03-26`, so a port answers `2025-11-25` to the same client.

**Workaround in the bindings.** The spec key `handshakeVersions` (core `compat.rs`) rewrites
`protocolVersion` in the `initialize` result; the Python `FastMCP` of mcp 1.x sets it to `["2024-11-05"]`
when the stated SDK version is below 1.7. Only the label changes: the engine keeps serving the revision it
negotiated. Over stdio that is invisible for the 2024-11-05 feature set. Over streamable HTTP it does not
work: the request after `initialize` is refused with `Unsupported protocol version: 2024-11-05`
(seen with `bindings/python/tests/_client.py`, which sends `MCP-Protocol-Version: 2025-11-25`).

**Proposed change.** Let a server name the revisions it accepts and answers with (2024-11-05 included, with
that revision's rules: no `MCP-Protocol-Version` header required, no `title`, no `outputSchema`), or at least
let the HTTP transport take the session's revision from what the service answered.

## Session path: a call's progress and log notifications belong on its POST response (from `progress-harness`)

**Seen.** With a session (2025-11-25 and earlier), a `tools/call` that carries `_meta.progressToken` and
whose handler reports progress is answered `application/json` with the result alone. The notifications go
to the session's GET stream if one is open and are dropped otherwise. FastMCP 4.2.12 and the `mcp` SDK
answer the same request with `text/event-stream`: the notifications in order, then the result (the
TypeScript SDK likewise). Where it comes from:

- `transport/http/session.rs:103-112`: the session's router gets one session-wide notification sender;
  `spawn_notification_forwarder` (`session.rs:481-498`) serialises each notification into a broadcast
  channel, "Best effort: if no subscribers, the message is dropped".
- The only subscribers are `handle_get` (`handlers.rs:1848`) and the `subscriptions/listen` stream
  (`handlers.rs:1692`).
- `handle_post` on the session path (`handlers.rs:1262-1306`) races the call against one thing only, a
  server-to-client request (`associated_request_rx`), and otherwise builds the answer with
  `axum::Json(response)` (`handlers.rs:1360-1364`). Nothing a handler notifies can reach that response.
- The 2026-07-28 path already does the right thing: a per-request notification channel
  (`handlers.rs:545-566`, `with_request_notification_sender`) and an upgrade to SSE on the first message.

**Workaround in the bindings.** `bindings/core/src/post_stream.rs`: a middleware in front of the
transport gives every POST that accepts `text/event-stream` a channel, the transport bridges it into the
request context (`bridge_extension`), and `ctx::progress` / `ctx::log` send to it instead of to the
session. The first message turns the response into SSE; a call that reports nothing keeps the engine's
response byte for byte. `http.postNotifications: false` turns it off. What the workaround cannot do:
the SSE response is committed before the engine has answered, so it carries the `MCP-Protocol-Version`
the client sent rather than the one the engine would set; it has no event ids and is not resumable; and
list-changed / resource-updated notifications sent from a handler still go to the session stream.

**Proposed change.** On the session path, give each request a notification sender of its own, as the
2026-07-28 path does, for the request-scoped kinds (`Progress`, `LogMessage`), and upgrade the POST to
SSE on the first message when the client accepts it (the `associated_request_sse_response` machinery
already writes such a stream). Keep the session-wide sender for everything else and as the fallback
when the client does not accept SSE.

## Progress values are `f64`: a whole number is sent as `5.0` (from `progress-harness`)

**Seen.** `ProgressParams.progress` and `.total` are `f64` (`tower-mcp-types/src/protocol.rs:1042-1045`),
and `RequestContext::report_progress{,_sync}` take `f64` (`context.rs:844`, `867`), so `progress(5, 10)`
is written `"progress":5.0,"total":10.0`. That matches the Python originals, whose models declare
`progress: float` (FastMCP 4.2.12 with `mcp` 2.4.1 and `mcp` 1.30 both send `1.0` for `report_progress(1, 2)`:
measured). It does not match the TypeScript SDK, where `JSON.stringify` writes `5`.

**Workaround in the bindings.** On the POST response (above) the bindings serialise the notification
themselves: the Node package writes whole numbers without a fraction, the Python package writes floats.
On every path the engine serialises (stdio, the GET stream, 2026-07-28) the Node package still sends
`5.0`.

**Proposed change.** Type both fields as `serde_json::Number` (or an enum of integer and float) and let
`report_progress` take `impl Into<Number>`, so what the handler passed is what is sent.

## What the bundled browser servers needed (from `port-js-d`)

Found while porting `chrome-devtools-mcp` and `@playwright/mcp` (both act on the handshake and ask the
client for its roots).

- **Unknown members of typed definitions are dropped.** `chrome-devtools-mcp` lists its tools with
  `annotations.category` and `annotations.conditions`. `ToolAnnotations` has no catch-all, so a `tools/list`
  answered through the bindings loses them (the only request of 166 that port does not match; not worked
  around). Proposal: `#[serde(flatten)] extra: Map<String, Value>` on `ToolAnnotations` (and the other
  definition types), or the `McpRouter::method_handler` proposed above, which returns a `Value` as it is.
  Since worked around for tool annotations only (`bindings/core/src/annotations_extra.rs`): the members
  ride in the definition's `_meta` under a private key and are moved back in the serialized message, by a
  writer in front of stdout and an HTTP middleware, which parse and re-serialize every `tools/list` answer
  that has them. It also makes such a server use the bindings' own stdio streams instead of the engine's
  reactor-driven pipes. The catch-all would remove all of that.
- **A hook for client notifications.** `notifications/initialized` is consumed by the transport; nothing
  tells the application. The SDKs' `oninitialized` runs at that moment (servers ask for `roots/list` there).
  Worked around over stdio only: the pump in `bindings/core/src/stdio_gate.rs` sends a request with an
  unknown method in behind the notification (`tower-mcp.initialized`), holds input until it is answered and
  keeps the answer from the client; the first request after a handshake is what the compat layer already
  takes as the signal. Over HTTP the callback still waits for the client's next request. Proposal:
  `McpRouter::on_notification(|notification, session| ...)`.
- **A client request without params is written as `"params":null`.** `RequestContext::request_raw(method,
  Value::Null)` (and the typed helpers for `roots/list`) serialise the null; JSON-RPC 2.0 allows an object,
  an array or no member, and the SDKs omit it. Worked around over stdio: the same pump's writer drops a
  trailing top-level `"params":null`. Over HTTP it is still written. Proposal: omit `params` when it is null.

## What `jupyter-mcp-server` and `serena-agent` needed (from `port-py-b`)

Found while porting two servers written against the internals of the official Python SDK (mcp 2.x).

- **Request methods of an extension cannot be served.** `jupyter-mcp-server` registers
  `MCPServer(extensions=[TasksExtension()])`, whose `methods()` bind `tasks/get`, `tasks/list`,
  `tasks/cancel` and `tasks/result` with the extension's own result shapes, and whose
  `intercept_tool_call` turns a `tools/call` that carries `task` into a task of that store. Through the
  binding the methods answer `-32601` (`tasks/list`) and a task-augmented call is refused by the engine
  (`-32602 Tool '...' does not support async tasks`) before any handler runs. `McpResponse` has no variant
  for a result the application shaped, so `bindings/core` cannot route `McpRequest::Unknown` to the
  language side either. Not worked around: the port advertises `io.datalayer/tasks` (as the original does)
  and does not serve it. Proposal: the `McpRouter::method_handler(method, |params, ctx| -> Value)` proposed
  above, applied before the engine's own handling of `tasks/*` and of `tools/call` with `task`, or a
  per-server switch that leaves `task` on `tools/call` to the application.
- **`logging/setLevel` has no hook.** The SDK lets a server take the method
  (`Server.add_request_handler("logging/setLevel", ...)`) to keep a level per session. The engine keeps the
  level itself; the binding turns the capability on and the server's handler is never called. Proposal:
  `McpRouter::on_set_level(|level, session| ...)`, or the method handler above.
- **A resource template has no `annotations` in `bindings/core`'s spec** (the engine's builder has them).
  Added to `TemplateSpec` in `bindings/core` (additive); nothing needed in `crates/`.
- **`prompts/get` of an unknown name: the code is fixed.** mcp 2.0 to 2.2 answers it with code `0` (and
  `Unknown prompt: <name>` as the message, which the harness does not compare). Worked around in
  `bindings/core` (`unknownPromptCode`, as `unknownResourceCode` already does for resources) by rewriting
  the engine's error where its message is `Prompt not found: <name>`. Proposal: let the router take the
  error for an unknown tool, resource and prompt from the application (code, message, data).

## Allocation across threads caps HTTP throughput (found by `bindings/bench`)

**What was measured.** `bindings/bench/native-echo` (one `echo` tool on `McpRouter` +
`HttpTransport`, no binding) answers about 30,000 `tools/call` per second at 32 keep-alive
connections on a 4-core machine, and nearly the same with one tokio worker (26,000) as with
four (30,700): more threads do not help. The same load client drives a bare axum handler with
canned replies at 160,000 per second on the same machine, so neither the client nor the
loopback is the limit. Stack samples of the busy server show worker threads waiting in
glibc's `_int_free` → `__lll_lock_wait_private`: a request's buffers are allocated on one
worker and freed on another, which takes a contended arena lock. With mimalloc as the global
allocator (`cargo build -p tm-native-echo --features mimalloc`) the same server answers
43,000 per second with four workers (+40%) and 28,400 with one (+9%).

**Workaround in the bindings.** None in the tree yet. A binding can set its own global
allocator in its `cdylib` (measured for Python in the bench agent's report: +24% alone, and
about +97% together with long-lived Python thread states on engine threads).

**Proposed change.** None is required: the allocator is the embedding binary's choice. Worth
a line in the engine's performance notes, and worth a look at how many allocations one
`tools/call` makes on the HTTP path (about 38 µs of CPU per request with one worker).

## What three large FastMCP 4.2 servers needed (from `port-py-e`)

Found porting `mcp-brasil`, `code-review-graph` and `basic-memory`. Each is worked around in
`bindings/core` (spec fields, all optional) and the Python shim; nothing in `crates/` was touched.

- **A tool that can be called but is not listed.** FastMCP's search transforms list a few pinned
  tools plus `search_tools` and `call_tool`, and keep the rest callable by name. The router lists
  every registered tool. Workaround: spec field `unlistedTools`; `bindings/core` removes those
  names from each `tools/list` page after the engine built it (so a page can come back shorter
  than the page size). Proposal: a `listed(false)` flag on `ToolBuilder`, honoured by the
  router's listing and paging.
- **A template variable that spans slashes (`{path*}`), listed as written.** The engine's
  templates take RFC 6570 `{+path}` for that, and list the template as registered. Workaround:
  the shim registers `{+path}` and gives `listedTemplates` (registered → as written), which
  `bindings/core` puts back into `resources/templates/list`. Proposal: let
  `ResourceTemplateBuilder` take the listed `uriTemplate` separately from the matching pattern,
  or accept `{name*}` as a spelling of a multi-segment variable.
- **`serverInfo.icons` from a spec.** Added `icons` to `bindings/core`'s spec and passed to
  `McpRouter::server_icons`; nothing needed in `crates/`.
- **`skills/list` (2026-07-28) for skills that are resources.** FastMCP's skill providers expose
  each skill as `skill://<name>/<file>` resources and answer `skills/list` from them. The shim
  serves the resources and declares the extension, and cannot answer `skills/list`: there is no
  way to register a handler for a method the router does not know. Proposal: the method handler
  asked for above (`McpRouter::on_request(method, handler)`), or a `skills` registry.
- **A hook on `initialize`.** FastMCP middleware has `on_initialize` (basic-memory reads the
  client's name there). A binding sees the client's parameters only later, through the session.
  Proposal: `McpRouter::on_initialize(|params, session| ...)`.
- **HTTP `Host` check by "any IP address".** `code-review-graph` accepts any IP-address `Host`
  on a non-loopback bind and a list of names otherwise. `allowed_hosts` takes names only, so the
  port asks the operator to name the address. Proposal: a predicate form,
  `HttpTransport::host_filter(|host| ...)`.

## From the Node fidelity work (lenient results, progress numbers, answer order)

Worked around in `bindings/core` and the Node package; nothing in `crates/` was touched.

- **Progress numbers are `f64`, so a whole value is written `5.0`.** `ProgressParams.progress` and
  `total` are `f64`; a server on the TypeScript SDK writes `5`. Workaround: spec field `jsNumbers`;
  `bindings/core` rewrites `notifications/progress` in the serialized message, under the stdio writer
  and in a layer over the HTTP transport's event streams (`progress_numbers.rs`). It costs one
  substring search per message written and a parse of each progress notification. Proposal: carry
  the two members as `serde_json::Number` (or an integer-or-float enum), so a binding passes on what
  the handler gave.
- **A response without `result`.** SDK 1.0.x writes `{"jsonrpc":"2.0","id":1}` when a handler returns
  `undefined`. `McpResponse::Raw(Value)` cannot say "no member", so the bindings write
  `"result":null` there (asserted as a known difference in `bindings/node/test/sdk-results.test.mjs`).
  Proposal: none needed unless a port depends on it; noted for completeness.
- **An answer can overtake a notification sent just before it** (already listed above for stdio and
  the GET stream). The Node addon still holds such an answer back 2 ms; it no longer does so when
  the notification went on the call's own POST response, where `bindings/core` keeps the order.
  With an ordered write path in the engine the hold could go everywhere.
- **`"isError": false` written out, and the wording of four refusals.** The Python frameworks
  serialize `isError` when it is false; `CallToolResult` skips it. They also word an unknown URI, an
  unknown prompt and a prompt called without a required argument differently (and without `data`),
  and send `"data": ""` when `arguments` is no object. Workaround, all in `bindings/core`'s compat
  layer and off by default: `explicitIsErrorFalse` (the result is turned into a `Value` and sent as
  `McpResponse::Raw`), `unknownResourceMessage`, `unknownPromptMessage`,
  `missingPromptArgumentsMessage` / `...Code` / `...Data`, `unknownResourceData`,
  `invalidArgumentsData`. The refusals are recognized by the engine's own message text
  (`Resource not found: <uri>`, `Prompt not found: <name>`) and by `data.missingArguments`, so a
  change of that wording in the engine silently turns the options off. `explicitIsErrorFalse` costs
  a second conversion of every successful result (measured: about 2% of echo throughput at 32
  connections on Node, about 5% on the FastMCP-shaped Python surface). Proposal: typed error kinds
  on `JsonRpcError` (or distinct codes in `data`) for the three refusals, and a serialization switch
  for `isError` on `CallToolResult`.
- **Requests read back to back can reach their handlers in either order.**
  `BidirectionalStdioTransport` spawns a task per request on the multi-threaded runtime, so two
  requests a client writes in one go start in whatever order the workers pick them up. The
  TypeScript SDK starts each handler as it reads the message, in order; a server whose handlers
  share state (a browser page, a queue) therefore behaves differently when a client pipelines.
  Measured with a tool that records the order its calls started, eight calls in one write: out of
  order in 60 of 60 runs before, 0 of 60 with the workaround. Workaround: spec field
  `stdioOrderedDispatch` (default on for Node and Python over stdio); the pipe `bindings/core` already puts in
  front of the transport (`stdio_gate.rs`) passes a request on only once the one before it has been
  handed to the host (`tower_mcp_host::stdio_dispatched`, called by the addon right after it has
  queued the call for the JavaScript thread) or answered, at most 200 ms later. Requests still run
  concurrently; only their start is in order. It costs one wake-up of the pump task per request.
  Proposal: an option on the transport to call the service for each request, up to its first
  suspension, before the next message is read (or simply to preserve arrival order on dispatch).
  Test: `bindings/node/test/fixtures/stdio-order.mjs`.
