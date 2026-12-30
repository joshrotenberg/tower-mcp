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
