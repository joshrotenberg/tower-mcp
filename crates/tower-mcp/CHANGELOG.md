# Changelog

All notable changes to this project will be documented in this file.

## [0.31.2] - 2027-01-02

### Bug Fixes

- **client:** Deliver buffered HTTP replies before session loss ([#1792](https://github.com/joshrotenberg/tower-mcp/pull/1792))
- **http:** Serialize session restore and removal ([#1793](https://github.com/joshrotenberg/tower-mcp/pull/1793))
- **client:** Honor empty SSE event IDs when reconnecting ([#1822](https://github.com/joshrotenberg/tower-mcp/pull/1822))
- **oauth:** Require iss and aud claims when expected values are set ([#1819](https://github.com/joshrotenberg/tower-mcp/pull/1819))



## [0.31.1] - 2026-12-29

### Features

- **apps:** Implement FromStr for McpAppUri ([#1803](https://github.com/joshrotenberg/tower-mcp/pull/1803))



## [0.31.0] - 2026-12-21

### Bug Fixes

- **http:** Close the legacy GET event stream when its session ends (closes #1754) ([#1770](https://github.com/joshrotenberg/tower-mcp/pull/1770))
- **http:** Release a session's notification task when it ends (closes #1772) ([#1777](https://github.com/joshrotenberg/tower-mcp/pull/1777))
- [**breaking**] **macros:** Expose raw and keyword prompt argument names without r# (closes #1765) ([#1769](https://github.com/joshrotenberg/tower-mcp/pull/1769))
- **websocket:** Answer malformed JSON with -32700 in both receive loops ([#1779](https://github.com/joshrotenberg/tower-mcp/pull/1779))
- **websocket:** Bound the initialize queue
- **resources:** Match percent-encoded URI template literals

### Features

- **stdio:** Add spawn_command_in_job for Windows process trees (closes #1763) ([#1778](https://github.com/joshrotenberg/tower-mcp/pull/1778))



## [0.30.4] - 2026-12-15

### Bug Fixes

- **macros:** Support raw Rust identifiers in handler attributes (closes #1762) ([#1764](https://github.com/joshrotenberg/tower-mcp/pull/1764))
- **deps:** Require serde_json 1.0.157 ([#1768](https://github.com/joshrotenberg/tower-mcp/pull/1768))

### Security

- With `serde_json` below 1.0.157, one small nested request overflows the stack and
  aborts an HTTP or WebSocket server (RUSTSEC-2026-0650, #1767). Earlier tower-mcp
  releases allow the affected versions. Servers that stay on one can run
  `cargo update -p serde_json`, then rebuild and redeploy.



## [0.30.3] - 2026-12-04

### Bug Fixes

- **proxy:** Return namespaced URIs from resources/read ([#1746](https://github.com/joshrotenberg/tower-mcp/pull/1746))
- **transport:** Answer requests whose handler panics ([#1748](https://github.com/joshrotenberg/tower-mcp/pull/1748))

### Documentation

- **changelog:** Add request_meta to 0.30.2 ([#1742](https://github.com/joshrotenberg/tower-mcp/pull/1742))



## [0.30.2] - 2026-12-03

### Bug Fixes

- **proxy:** Keep the backend's JSON-RPC error code and data ([#1738](https://github.com/joshrotenberg/tower-mcp/pull/1738))

### Features

- **context:** Expose the raw request _meta to handlers ([#1741](https://github.com/joshrotenberg/tower-mcp/pull/1741))



## [0.30.1] - 2026-12-01

### Bug Fixes

- **client:** Remaining HTTP paths that close the transport or strand a request ([#1725](https://github.com/joshrotenberg/tower-mcp/pull/1725))
- **client:** Do not serve stale cache entries over authoritative JSON-RPC errors ([#1726](https://github.com/joshrotenberg/tower-mcp/pull/1726))
- **http:** Idle session cleanup can drop an active associated-response stream ([#1727](https://github.com/joshrotenberg/tower-mcp/pull/1727))
- **client:** Keep typed delivery for initialized and inline send failures ([#1736](https://github.com/joshrotenberg/tower-mcp/pull/1736))

### Features

- **tool:** Restart-resume handler for live task tools ([#1728](https://github.com/joshrotenberg/tower-mcp/pull/1728))
- **client:** Typed delivery state on request errors ([#1732](https://github.com/joshrotenberg/tower-mcp/pull/1732))
- **client:** Track and replay resource subscriptions ([#1733](https://github.com/joshrotenberg/tower-mcp/pull/1733))
- **client:** Opt-in reconnecting client with delivery-aware retry ([#1734](https://github.com/joshrotenberg/tower-mcp/pull/1734))



## [0.30.0] - 2026-11-29

### Bug Fixes

- [**breaking**] **types:** Preserve declared ToolAnnotations hints ([#1721](https://github.com/joshrotenberg/tower-mcp/pull/1721))



## [0.29.2] - 2026-11-28

### Bug Fixes

- **client:** Send MCP-Protocol-Version from the negotiated initialize result ([#1718](https://github.com/joshrotenberg/tower-mcp/pull/1718))



## [0.29.1] - 2026-11-27

### Bug Fixes

- **client:** Keep the HTTP transport open after one background POST fails ([#1714](https://github.com/joshrotenberg/tower-mcp/pull/1714))



## [0.29.0] - 2026-11-27

### Bug Fixes

- **oauth:** Enforce the configured JWT audience ([#1689](https://github.com/joshrotenberg/tower-mcp/pull/1689))
- **router:** Reject cursors on unpaginated listings ([#1690](https://github.com/joshrotenberg/tower-mcp/pull/1690))
- **client:** Recover from legacy SSE listener session expiry ([#1691](https://github.com/joshrotenberg/tower-mcp/pull/1691))
- **client:** Resolve 2026-07-28 input requests off the message loop ([#1708](https://github.com/joshrotenberg/tower-mcp/pull/1708))
- **server:** Send notifications/cancelled when an outgoing elicitation or sampling request is abandoned ([#1707](https://github.com/joshrotenberg/tower-mcp/pull/1707))
- **channel:** Forward client notifications/cancelled to the router ([#1711](https://github.com/joshrotenberg/tower-mcp/pull/1711))
- **websocket:** Dispatch requests off the socket loop so handlers can sample and elicit ([#1712](https://github.com/joshrotenberg/tower-mcp/pull/1712))

### Documentation

- **client:** Demonstrate host-mediated elicitation and sampling ([#1701](https://github.com/joshrotenberg/tower-mcp/pull/1701))

### Features

- [**breaking**] **oauth:** Migrate JWT validation to jsonwebtoken 12 ([#1681](https://github.com/joshrotenberg/tower-mcp/pull/1681))
- **client:** Reusable pre-dispatch tool-call policy hook ([#1702](https://github.com/joshrotenberg/tower-mcp/pull/1702))
- **client:** Expose the server request id to ClientHandler ([#1706](https://github.com/joshrotenberg/tower-mcp/pull/1706))



## [0.28.0] - 2026-11-24

### Bug Fixes

- **client:** Validate protocol during HTTP session recovery ([#1665](https://github.com/joshrotenberg/tower-mcp/pull/1665))
- **oauth:** Bound OAuth and JWKS response bodies ([#1666](https://github.com/joshrotenberg/tower-mcp/pull/1666))
- **http:** Close long-lived streams on graceful shutdown ([#1672](https://github.com/joshrotenberg/tower-mcp/pull/1672))
- [**breaking**] **types:** Preserve task wire extension fields. Use the `DetailedTask` constructors and add `..` to variant patterns that only need the typed fields. ([#1673](https://github.com/joshrotenberg/tower-mcp/pull/1673))
- **http:** Classify malformed POST bodies and invalid JSON-RPC messages ([#1674](https://github.com/joshrotenberg/tower-mcp/pull/1674))
- **skills:** Align name validation, blob encoding and directory reads ([#1675](https://github.com/joshrotenberg/tower-mcp/pull/1675))
- **skills:** Anchor on-disk loading to directory handles ([#1677](https://github.com/joshrotenberg/tower-mcp/pull/1677))

### Features

- **proxy:** Add opt-in backend setup deadlines and stream health results ([#1678](https://github.com/joshrotenberg/tower-mcp/pull/1678))



## [0.27.0] - 2026-11-16

### Bug Fixes

- **client:** Bound list_all pagination with a page budget ([#1648](https://github.com/joshrotenberg/tower-mcp/pull/1648))
- **client:** Never parse a truncated HTTP error body as JSON-RPC ([#1649](https://github.com/joshrotenberg/tower-mcp/pull/1649))
- [**breaking**] **oauth-client:** Bound proactive refresh by token lifetime ([#1651](https://github.com/joshrotenberg/tower-mcp/pull/1651))
- [**breaking**] **types:** Preserve additional top-level capabilities ([#1650](https://github.com/joshrotenberg/tower-mcp/pull/1650))
- **client:** Decode SSE lines from bytes so split code points survive ([#1658](https://github.com/joshrotenberg/tower-mcp/pull/1658))
- [**breaking**] **types:** Model every SEP-1330 elicitation enum shape ([#1659](https://github.com/joshrotenberg/tower-mcp/pull/1659))
- [**breaking**] **oauth-client:** Apply an address policy to server-supplied URLs ([#1660](https://github.com/joshrotenberg/tower-mcp/pull/1660))
- [**breaking**] **router:** Answer -32601 for methods whose capability is not advertised ([#1661](https://github.com/joshrotenberg/tower-mcp/pull/1661))



## [0.26.1] - 2026-11-15

### Bug Fixes

- **proxy:** Stage backend replacement before atomic publication ([#1643](https://github.com/joshrotenberg/tower-mcp/pull/1643))

### Features

- Implement the Skills extension (SEP-2640) ([#1642](https://github.com/joshrotenberg/tower-mcp/pull/1642))

### Testing

- **childproc:** Widen SIGTERM test grace to stop a macOS CI flake ([#1641](https://github.com/joshrotenberg/tower-mcp/pull/1641))



## [0.26.0] - 2026-11-10

### Upgrade notes

- **`OAuthAuthCodeConfig` has a new public field, `refresh_scope_policy` (breaking).** A struct literal that lists every field no longer compiles; add `..Default::default()` or set the field. The default, `OAuthRefreshScopePolicy::SendGranted`, keeps the previous refresh behavior. `Omit` and `Narrow(scopes)` are also available, on the config or through `OAuthAuthorizationFlowBuilder::refresh_scope_policy` (#1626).
- **Expired DCR client secrets are not reused.** `OAuthClientRegistration` keeps the server's `client_secret_expires_at`. A stored registration whose secret has expired is re-registered, or the flow fails with the new `OAuthClientError::ClientSecretExpired`. Registrations serialized before this release load with the expiry unknown and are used as before (#1626).
- **Initial response timeout on the 2026-07-28 HTTP path, on by default.** When a stateless call produces nothing for 30 s, the transport commits `200 text/event-stream`, sends keepalive comments every 30 s, and delivers the result as the last event. After that commit the HTTP status cannot change, so a later error that would have been HTTP 400 or 404 arrives as an in-band JSON-RPC error under the 200. Calls that finish within the interval are unaffected. Use `HttpTransport::initial_response_timeout(None)` for the previous behavior, or pass another duration. Legacy session requests and `subscriptions/listen` are not affected (#1627).
- **`Accept` parsing for the legacy GET stream.** `text/event-stream` is now matched whole and case-insensitively across every `Accept` field, with parameters and quoted strings handled, and an entry with `q=0` is refused. Wildcards such as `*/*` still do not open the stream (#1627).
- **Client SSE detection.** The client treats a response as SSE only when its media type is exactly `text/event-stream`, not a type that merely starts with it (#1628).
- **`x-mcp-header` annotations** are read from the schema locations the spec defines, on both client and server, and a tool input property that is itself named `x-mcp-header` no longer causes HTTP 400 (#1628).
- **Cache hints.** A response served from the client cache reports the remaining `ttlMs` (0 once stale) instead of the original value. New `list_all_tools_with_cache_hints`, `list_all_resources_with_cache_hints`, `list_all_resource_templates_with_cache_hints` and `list_all_prompts_with_cache_hints` return an `AggregateList<T>` that keeps the hints across pages (#1629).
- **Final URL elicitation.** `tower-mcp-types` accepts and emits 2026-07-28 URL-mode elicitation without the removed `elicitationId`, through the new `ElicitRequestParams::FinalUrl` variant (#1630).
- **Client shutdown.** A command queued while the client message loop exits now gets an error reply instead of waiting forever. This fixes an occasional hang in `initialize` after a connection error, when no caller-side timeout is set (#1633).

### Bug Fixes

- **http:** Parse legacy SSE Accept values and start keepalives for silent final-protocol calls ([#1627](https://github.com/joshrotenberg/tower-mcp/pull/1627))
- **client:** Report remaining TTL from cache and add list helpers that keep cache hints ([#1629](https://github.com/joshrotenberg/tower-mcp/pull/1629))
- **client:** Match SSE media types exactly and walk real schema locations for x-mcp-header ([#1628](https://github.com/joshrotenberg/tower-mcp/pull/1628))
- **types:** Accept and emit final URL elicitation without the removed elicitationId ([#1630](https://github.com/joshrotenberg/tower-mcp/pull/1630))
- **client:** Release commands queued while the message loop exits ([#1633](https://github.com/joshrotenberg/tower-mcp/pull/1633))

### Features

- [**breaking**] **oauth-client:** Add a refresh scope policy and keep DCR client secret expiry ([#1626](https://github.com/joshrotenberg/tower-mcp/pull/1626))



## [0.25.1] - 2026-11-02

### Bug Fixes

- Require Tokio 1.53.3 or newer and use the replacement `AsyncFd` registration API
  for Unix stdio pipes, preserving compatibility with newer Tokio when warnings
  are denied (#1610).

### Dependencies

- Update optional JSON Schema validation to `jsonschema` 0.60 (#1610).
- Refresh repository dependency locks and conformance/interop tooling for security
  advisories (#1610, #1611). Applications must update their own lockfiles to receive
  transitive TLS dependency fixes.

## [0.25.0] - 2026-10-19

### Upgrade notes

- **HTTP session status codes (breaking).** On the 2025 session path, a request for an unknown, expired, terminated or other-principal session now gets HTTP 404, and a request missing a required `Mcp-Session-Id` gets HTTP 400, on POST, GET and DELETE. The JSON-RPC bodies (`-32005`, `-32006`) are unchanged. Spec clients (rmcp, the TypeScript and Python SDKs) now re-initialize on expiry; anything that expected HTTP 200 for these must accept 404/400. DELETE of an unknown id is 404 instead of 200, and a DELETE now removes a session held only in a shared `SessionStore` (#1591, #1597).
- **`McpClientBuilder` is no longer `UnwindSafe` / `RefUnwindSafe`,** because it can hold the new `trace_context_provider` closure (#1595).
- **HTTP client redirects.** The default client follows only 307 and 308; a 301, 302 or 303 now fails with a clear error instead of turning the POST into a bodyless GET. Configure the final URL for an endpoint that redirects (#1592).
- **`output_schema_for::<T>()`** describes `T` as it serializes. An always-written `Option` field is now required (nullable), and serialize-side renames apply. With `schema-validation`, structured content that omits such a field now fails output validation (#1593).
- **Request ids** written as integral floats (`1.0`) are accepted and answered with the integer (#1593).
- **Diagnostics.** HTTP and JWKS transport errors and logs no longer include URLs, response bodies, redirect targets or scope values; they report safe categories, status codes and known OAuth error codes. `HttpStatusDetails` still carries structured status data (#1586).
- **stdio.** On Linux, when stdin and stdout are pipes, the server transports use non-blocking I/O on a private file description instead of tokio's blocking pool, so a server exits after shutdown even if the client keeps stdin open. `StdioPipes::Shared` extends this to macOS pipes and sockets; `StdioPipes::Blocking` restores the old path (#1596).
- **`ChildProcessConnection::shutdown`** sends SIGTERM before SIGKILL, so it can take up to 10 s instead of 5 s (#1593).
- **New APIs:**
  - `replace_all` on the dynamic registries (one `list_changed`, returns a `RegistryChange`), `check_schema`, and `ResourceTemplateBuilder::handler_with_context` (#1584);
  - `McpClientBuilder::trace_context_provider` and the `guides::tracing` OpenTelemetry guide (#1595);
  - the `guides::local_runtime` guide for `!Send` runtimes, with `examples/lua-tools` as a worked example (#1584, #1587).

### Bug Fixes

- Redact sensitive HTTP and JWKS diagnostics ([#1586](https://github.com/joshrotenberg/tower-mcp/pull/1586))
- [**breaking**] **http:** Answer an unknown session id with 404 and a missing session id with 400 ([#1591](https://github.com/joshrotenberg/tower-mcp/pull/1591))
- **client:** Keep x-mcp-header mappings across tools/list pages and follow only 307/308 redirects ([#1592](https://github.com/joshrotenberg/tower-mcp/pull/1592))
- Accept integral-float request ids, build outputSchema for the serialize contract, SIGTERM before SIGKILL in childproc ([#1593](https://github.com/joshrotenberg/tower-mcp/pull/1593))
- **http:** DELETE removes a session that lives only in the shared SessionStore ([#1597](https://github.com/joshrotenberg/tower-mcp/pull/1597))

### Features

- Batch registry replace, check_schema, template context handler, !Send guide ([#1584](https://github.com/joshrotenberg/tower-mcp/pull/1584))
- **client:** Send W3C trace context on each request, and document OpenTelemetry linking ([#1595](https://github.com/joshrotenberg/tower-mcp/pull/1595))
- **stdio:** Serve piped stdio without tokio's blocking pool, so shutdown no longer waits on stdin ([#1596](https://github.com/joshrotenberg/tower-mcp/pull/1596))



## [0.24.0] - 2026-10-15

### Upgrade notes

- **Error codes (breaking).** An unknown, disabled or filtered tool or prompt is now answered `-32602` (Invalid params) on every protocol revision, as every supported spec revision specifies, instead of `-32601` (Method not found). `DenialBehavior::NotFound` produces `-32602` too. On the 2026-07-28 HTTP path, a handler's `-32602` stays in-band at HTTP 200 instead of becoming HTTP 400, which clients read as "fall back to `initialize`". Code or tests that match `-32601` for these cases must change (#1560).
- **HTTP client errors.** A 429 or 5xx no longer disconnects `HttpClientTransport`; only 404 and 410 without a session close it. Failed requests carry `httpStatus`, `retryAfter` and `wwwAuthenticate` in the error `data`, readable with `HttpStatusDetails::from_error` (#1559, #1565). Any 404 on a 2025-11-25 session request now re-initializes the session (#1565).
- **Client sessions.** A failed `initialize()` sends a DELETE for the session the server issued (#1570). `ClientTransport` gains `end_session`, with a default no-op.
- **Origin and Host.** A request with more than one `Origin` header gets 403, and userinfo, query, fragment or invalid-port origins are no longer treated as localhost. `WebSocketTransport` validates `Host` with the same defaults as HTTP (#1566).
- **`structuredContent`.** An explicit `"structuredContent": null` now decodes as `Some(Value::Null)` instead of `None` (#1568).
- **OAuth client.** With no explicit, challenge or protected-resource scopes, the authorization URL no longer lists the authorization server's `scopes_supported`. A confidential dynamic registration that returns no `client_secret` is an error at registration (#1569).
- **stdio.** A request the client cancels is no longer answered (#1552). When `drain_timeout` expires, in-flight handlers are cancelled and then aborted (#1562).

### Bug Fixes

- **tool:** Reject a non-object structuredContent on 2025 requests (closes #1540) ([#1541](https://github.com/joshrotenberg/tower-mcp/pull/1541))
- **client:** Accept servers that answer protocol version 2024-11-05 ([#1550](https://github.com/joshrotenberg/tower-mcp/pull/1550))
- Do not answer a request the client cancelled ([#1552](https://github.com/joshrotenberg/tower-mcp/pull/1552))
- [**breaking**] **http:** Keep handler -32602 errors in-band on 2026-07-28 and answer unknown tools and prompts with -32602 ([#1560](https://github.com/joshrotenberg/tower-mcp/pull/1560))
- **client:** Kill the stdio child when its transport is dropped ([#1543](https://github.com/joshrotenberg/tower-mcp/pull/1543))
- **client:** Keep the HTTP client usable after a 429 or 5xx and expose the status ([#1559](https://github.com/joshrotenberg/tower-mcp/pull/1559))
- **stdio:** Cancel in-flight handlers when drain_timeout expires ([#1562](https://github.com/joshrotenberg/tower-mcp/pull/1562))
- **http:** Restore the client's capabilities into router session state on SessionStore restore ([#1564](https://github.com/joshrotenberg/tower-mcp/pull/1564))
- **client:** Keep the HTTP status on a 401/403 JSON-RPC error and recover sessions on any background 404 ([#1565](https://github.com/joshrotenberg/tower-mcp/pull/1565))
- **http:** Clean up the session of a rejected initialize, harden Origin parsing, check Host on WebSocket ([#1566](https://github.com/joshrotenberg/tower-mcp/pull/1566))
- Preserve a null structuredContent, hide a non-object outputSchema from 2025 peers, answer non-integer request ids ([#1568](https://github.com/joshrotenberg/tower-mcp/pull/1568))
- **oauth-client:** Refresh with granted scopes, honor advertised auth methods, omit scope instead of AS scopes_supported ([#1569](https://github.com/joshrotenberg/tower-mcp/pull/1569))
- **client:** HTTP initialize ping deadlock, failed-initialize session cleanup, x-mcp-header types, cancellation on 2025 sessions ([#1570](https://github.com/joshrotenberg/tower-mcp/pull/1570))

### Documentation

- **session_store:** Load must not return an expired record (closes #1529) ([#1534](https://github.com/joshrotenberg/tower-mcp/pull/1534))

### Features

- **router:** Expose the initializing client's clientInfo to request handlers ([#1551](https://github.com/joshrotenberg/tower-mcp/pull/1551))
- **client:** Let StdioClientTransport callers stop the child's process group and read its exit status ([#1563](https://github.com/joshrotenberg/tower-mcp/pull/1563))



## [0.23.2] - 2026-09-29

### Features

- **context:** Read W3C trace context from request _meta (part of #1516) ([#1527](https://github.com/joshrotenberg/tower-mcp/pull/1527))
- Serve and accept 2025-06-18 sessions (closes #1514) ([#1525](https://github.com/joshrotenberg/tower-mcp/pull/1525))
- **tool:** Opt-in input and output schema validation (closes #1512, #1513) ([#1526](https://github.com/joshrotenberg/tower-mcp/pull/1526))

### Testing

- Reusable contract suites for the store traits (closes #1518) ([#1528](https://github.com/joshrotenberg/tower-mcp/pull/1528))



## [0.23.1] - 2026-09-29

### Documentation

- Correct the WebSocket client note and the roadmap version (closes #1517) ([#1520](https://github.com/joshrotenberg/tower-mcp/pull/1520))

### Features

- **http:** Bind HTTP sessions to the authenticated principal (closes #1515) ([#1519](https://github.com/joshrotenberg/tower-mcp/pull/1519))

  `HttpTransport` records the principal that initializes a session (by
  default the OAuth subject; override with `session_principal_resolver`) and
  answers a request for that session from any other principal, or from no
  principal, as if the session did not exist. Deployments without
  authentication are unaffected. With authentication enabled, sessions
  persisted by 0.23.0 have no stored principal, so their clients must
  re-initialize once after the upgrade. A resolver that panics or returns an
  empty principal makes `initialize` fail with 403.



## [0.23.0] - 2026-09-25

### Bug Fixes

- **stdio:** Drain bidirectional responses before shutdown ([#1457](https://github.com/joshrotenberg/tower-mcp/pull/1457))
- **types:** Reject a JSON-RPC response carrying both result and error (closes #1481) ([#1495](https://github.com/joshrotenberg/tower-mcp/pull/1495))
- **http:** Answer handler-produced protocol errors with HTTP 400 on 2026-07-28 (closes #1477) ([#1494](https://github.com/joshrotenberg/tower-mcp/pull/1494))

  On the 2026-07-28 path, a header mismatch (-32020), unsupported protocol
  version (-32022), or invalid params (-32602) error produced by the router, a
  handler, or a tower layer is now sent with HTTP 400 instead of 200. The
  JSON-RPC body is unchanged.
- **client:** Validate the protocol version the server selects (closes #1473) ([#1493](https://github.com/joshrotenberg/tower-mcp/pull/1493))
- **docs:** Gate the 2026-07-28 protocol_versions examples on the feature (closes #1490) ([#1492](https://github.com/joshrotenberg/tower-mcp/pull/1492))
- **framing:** Bound newline-delimited frame length (closes #1470) ([#1488](https://github.com/joshrotenberg/tower-mcp/pull/1488))

  A newline-delimited frame larger than the limit now fails the connection
  for that peer instead of buffering without bound. The default is 4 MiB for
  the stdio server transports and 16 MiB for `StdioClientTransport` and the
  child-process transport, which read responses; each exposes
  `max_frame_len(bytes)` to change it.
- **client:** Deliver an error when an HTTP response carries no reply to the request (closes #1465) ([#1484](https://github.com/joshrotenberg/tower-mcp/pull/1484))
- [**breaking**] **websocket:** Validate Origin on the WebSocket upgrade (closes #1464) ([#1485](https://github.com/joshrotenberg/tower-mcp/pull/1485))

  `WebSocketTransport` now applies the same `Origin` check as `HttpTransport`
  before upgrading. Requests without an `Origin` header and localhost origins
  are accepted; a browser client served from any other origin needs that
  origin in `WebSocketTransport::allowed_origins`, or
  `disable_origin_validation()`, or its handshake is answered with 403.
- **http:** Reject duplicate singleton MCP headers (closes #1468) ([#1487](https://github.com/joshrotenberg/tower-mcp/pull/1487))
- **oauth-client:** Reauthorize when a stored refresh token is rejected (closes #1463) ([#1486](https://github.com/joshrotenberg/tower-mcp/pull/1486))
- **client:** Stop tracking replies to server requests as client requests (closes #1466) ([#1497](https://github.com/joshrotenberg/tower-mcp/pull/1497))
- **transport:** Normalize Origin allowlist entries (closes #1476) ([#1498](https://github.com/joshrotenberg/tower-mcp/pull/1498))
- **docs:** Compile the deployment module only with http (closes #1499) ([#1500](https://github.com/joshrotenberg/tower-mcp/pull/1500))
- **oauth-client:** Implement invalidate() for the auth-code providers (closes #1467) ([#1496](https://github.com/joshrotenberg/tower-mcp/pull/1496))
- **client:** Bound buffered HTTP response bodies (closes #1469) ([#1501](https://github.com/joshrotenberg/tower-mcp/pull/1501))
- **http:** Route initialize to the session path regardless of its body version (closes #1474) ([#1502](https://github.com/joshrotenberg/tower-mcp/pull/1502))
- **oauth-client:** Coordinate refreshes across flows that share a token store (closes #1472) ([#1503](https://github.com/joshrotenberg/tower-mcp/pull/1503))
- [**breaking**] **client:** Stop following cross-origin redirects with credentials attached (closes #1475) ([#1504](https://github.com/joshrotenberg/tower-mcp/pull/1504))

  The HTTP client follows same-origin redirects only and never follows an
  https-to-http downgrade. A server that redirects to another origin now fails
  the request with an error naming the target. Set
  `HttpClientConfig::follow_cross_origin_redirects` to restore cross-origin
  redirects; reqwest then forwards custom headers and `mcp-session-id` to the
  new origin. A client passed through `HttpClientTransport::with_client` keeps
  its own redirect policy.
- **oauth-client:** Do not follow redirects on client-credentials token requests (closes #1506) ([#1507](https://github.com/joshrotenberg/tower-mcp/pull/1507))
- **client:** Honor cancellation of server-initiated requests (closes #1483) ([#1505](https://github.com/joshrotenberg/tower-mcp/pull/1505))
- **client:** Abort background tasks when the HTTP client transport is dropped (closes #1479) ([#1509](https://github.com/joshrotenberg/tower-mcp/pull/1509))
- **oauth-client:** Make PRM discovery skip mismatched candidates and match resources consistently (closes #1478) ([#1511](https://github.com/joshrotenberg/tower-mcp/pull/1511))

### Documentation

- [**breaking**] **middleware:** Document the fallible tower-resilience 0.13 builders ([#1458](https://github.com/joshrotenberg/tower-mcp/pull/1458))

### Features

- **mrtr:** Support request-state key rotation (closes #1471) ([#1489](https://github.com/joshrotenberg/tower-mcp/pull/1489))

  New request-state tokens use a `v2` format carrying a key id; `v1` tokens
  still decode. During a rolling upgrade from 0.22, replicas still on 0.22
  reject `v2` tokens as `UnsupportedVersion`, so an MRTR exchange that moves
  between old and new replicas in that window fails once and is retried from
  the start.
- **oauth-client:** Allow an explicit resource indicator on the auth-code flows (closes #1480) ([#1508](https://github.com/joshrotenberg/tower-mcp/pull/1508))

### Testing

- **tasks:** Pin declined and cancelled elicitation responses (closes #1426) ([#1434](https://github.com/joshrotenberg/tower-mcp/pull/1434))
- **stdio:** Isolate the frame-tracing tests into their own binary (closes #1435) ([#1436](https://github.com/joshrotenberg/tower-mcp/pull/1436))
- **tasks:** Keep the expiry worker out of the retirement signalling test ([#1510](https://github.com/joshrotenberg/tower-mcp/pull/1510))



## [0.22.2] - 2026-08-23

### Bug Fixes

- **http:** Authorize final task subscriptions ([#1406](https://github.com/joshrotenberg/tower-mcp/pull/1406))
- **http:** Bound final subscription streams ([#1408](https://github.com/joshrotenberg/tower-mcp/pull/1408))
- **router:** Authorize resource template access ([#1410](https://github.com/joshrotenberg/tower-mcp/pull/1410))
- **http:** Isolate legacy resource subscriptions ([#1411](https://github.com/joshrotenberg/tower-mcp/pull/1411))
- **oauth:** Bind validate adapter audience ([#1413](https://github.com/joshrotenberg/tower-mcp/pull/1413))
- **tracing:** Redact protocol frame payloads ([#1414](https://github.com/joshrotenberg/tower-mcp/pull/1414))
- **router:** Authorize completion references ([#1415](https://github.com/joshrotenberg/tower-mcp/pull/1415))
- **http:** Refresh live session expiry ([#1416](https://github.com/joshrotenberg/tower-mcp/pull/1416))

### Documentation

- **http:** Fix final curl examples ([#1417](https://github.com/joshrotenberg/tower-mcp/pull/1417))
- Add crates.io downloads badge ([#1424](https://github.com/joshrotenberg/tower-mcp/pull/1424))

### Features

- **tasks:** Construct task resume contexts ([#1412](https://github.com/joshrotenberg/tower-mcp/pull/1412))
- **stdio:** Layer bidirectional transport ([#1418](https://github.com/joshrotenberg/tower-mcp/pull/1418))
- **tasks:** Add task owner resolver ([#1419](https://github.com/joshrotenberg/tower-mcp/pull/1419))
- **tasks:** Add live execution lifecycle handle ([#1420](https://github.com/joshrotenberg/tower-mcp/pull/1420))
- **tasks:** Add configurable TTL and expiry cleanup ([#1421](https://github.com/joshrotenberg/tower-mcp/pull/1421))
- **tasks:** Bound in-memory task retention ([#1422](https://github.com/joshrotenberg/tower-mcp/pull/1422))

### Testing

- Eliminate task presence timing race ([#1423](https://github.com/joshrotenberg/tower-mcp/pull/1423))



## [0.22.1] - 2026-08-21

### Bug Fixes

- **transport:** Keep the request id on inspection error responses (closes #1372) ([#1373](https://github.com/joshrotenberg/tower-mcp/pull/1373))
- **client:** React to a 401 challenge so an expired token re-authenticates (closes #1370) ([#1374](https://github.com/joshrotenberg/tower-mcp/pull/1374))
- **tasks:** Restore TaskContext during task replay ([#1387](https://github.com/joshrotenberg/tower-mcp/pull/1387))

### Documentation

- Enforce missing_docs on the published crates (closes #1365) ([#1366](https://github.com/joshrotenberg/tower-mcp/pull/1366))
- Mark the features deprecated in 2026-07-28 (closes #1371) ([#1375](https://github.com/joshrotenberg/tower-mcp/pull/1375))

### Features

- **client:** Configure final per-request log level ([#1405](https://github.com/joshrotenberg/tower-mcp/pull/1405))

### Refactor

- **router:** Split impl McpRouter and the router-adjacent free items ([#1256](https://github.com/joshrotenberg/tower-mcp/pull/1256)) ([#1362](https://github.com/joshrotenberg/tower-mcp/pull/1362))
- **tool:** Split the service and task types out of tool.rs ([#1256](https://github.com/joshrotenberg/tower-mcp/pull/1256)) ([#1363](https://github.com/joshrotenberg/tower-mcp/pull/1363))

### Testing

- **http:** Cover the stateless SSE notification fallback ([#1367](https://github.com/joshrotenberg/tower-mcp/pull/1367)) ([#1369](https://github.com/joshrotenberg/tower-mcp/pull/1369))



## [0.22.0] - 2026-08-12

### Bug Fixes

- **tasks:** Only resume a task when an update actually answered something ([#1247](https://github.com/joshrotenberg/tower-mcp/pull/1247))
- **stdio:** Stop a saturated request limit from starving control traffic ([#1254](https://github.com/joshrotenberg/tower-mcp/pull/1254))
- **tasks:** Enforce input request key uniqueness over a task's lifetime ([#1248](https://github.com/joshrotenberg/tower-mcp/pull/1248))
- **stdio:** Keep inbound notification routing when layering or going silent ([#1257](https://github.com/joshrotenberg/tower-mcp/pull/1257))
- **extract:** Mention bridge_extension in the missing-extension message ([#1277](https://github.com/joshrotenberg/tower-mcp/pull/1277))
- **tool:** Re-export McpTool, McpResource, and McpPrompt from the crate root ([#1278](https://github.com/joshrotenberg/tower-mcp/pull/1278))
- **resource:** Stop percent decoding from panicking on multibyte input ([#1279](https://github.com/joshrotenberg/tower-mcp/pull/1279))
- **server:** Make resources.subscribe reflect configured and version support ([#1283](https://github.com/joshrotenberg/tower-mcp/pull/1283))
- **stdio:** Never answer a notification, and stop leaking a type name ([#1284](https://github.com/joshrotenberg/tower-mcp/pull/1284))
- **auth:** Match the authorization scheme case-insensitively ([#1289](https://github.com/joshrotenberg/tower-mcp/pull/1289))
- **stdio:** Keep the transport alive when stdin carries invalid UTF-8 ([#1292](https://github.com/joshrotenberg/tower-mcp/pull/1292))
- **tool:** Preserve live handlers through clone and prefix ([#1298](https://github.com/joshrotenberg/tower-mcp/pull/1298))
- **test:** Stop the version drift scan reading gitignored paths ([#1299](https://github.com/joshrotenberg/tower-mcp/pull/1299))
- **client:** Keep the stdio client alive when a server writes invalid UTF-8 ([#1300](https://github.com/joshrotenberg/tower-mcp/pull/1300))
- **tasks:** Make TaskStore cancellation tokens constructible ([#1302](https://github.com/joshrotenberg/tower-mcp/pull/1302))
- **tasks:** Close the live-task cancellation registration and outcome races ([#1304](https://github.com/joshrotenberg/tower-mcp/pull/1304))
- **tasks:** Cover live handlers with catch_panics and clean up unconditionally ([#1307](https://github.com/joshrotenberg/tower-mcp/pull/1307))
- **session:** Require an initialize request before initialized opens a session ([#1311](https://github.com/joshrotenberg/tower-mcp/pull/1311))
- **client:** Strip a UTF-8 BOM on the client receive paths ([#1314](https://github.com/joshrotenberg/tower-mcp/pull/1314))
- **resource,prompt:** Close two of the three public surface gaps ([#1315](https://github.com/joshrotenberg/tower-mcp/pull/1315))
- **router:** Key the in-flight registry by dispatch, not request id ([#1312](https://github.com/joshrotenberg/tower-mcp/pull/1312))
- **prompt:** Reject a prompts/get missing a required argument ([#1323](https://github.com/joshrotenberg/tower-mcp/pull/1323))
- Error semantics change depending on how a resource or prompt is registered (closes #1280) ([#1327](https://github.com/joshrotenberg/tower-mcp/pull/1327))
- **oauth:** Match Bearer scheme case-insensitively in resource-server middleware (closes #1337) ([#1342](https://github.com/joshrotenberg/tower-mcp/pull/1342))
- **http:** Loopback validation compares scheme and host by exact bytes (closes #1341) ([#1344](https://github.com/joshrotenberg/tower-mcp/pull/1344))
- **childproc:** Correlate responses by id, frame over bytes, strip BOM (closes #1334) ([#1343](https://github.com/joshrotenberg/tower-mcp/pull/1343))
- **websocket:** Apply the full frame classification to the bidirectional path (closes #1335) ([#1351](https://github.com/joshrotenberg/tower-mcp/pull/1351))
- **http:** Strip a BOM on the server body path and preserve the request id (closes #1336) ([#1352](https://github.com/joshrotenberg/tower-mcp/pull/1352))
- **tool:** Return an error for direct live-only calls ([#1332](https://github.com/joshrotenberg/tower-mcp/pull/1332))
- **http:** Reject a bracketed IPv6 host with a trailing suffix (closes #1350) ([#1355](https://github.com/joshrotenberg/tower-mcp/pull/1355))
- **tasks:** Harden task error boundaries ([#1348](https://github.com/joshrotenberg/tower-mcp/pull/1348))
- **transport:** Route transport error responses through the disclosure policy (closes #1354) ([#1360](https://github.com/joshrotenberg/tower-mcp/pull/1360))
- **oauth:** Match cache-control directives case-insensitively (closes #1358) ([#1361](https://github.com/joshrotenberg/tower-mcp/pull/1361))

### Documentation

- Trim the README to the essentials ([#1268](https://github.com/joshrotenberg/tower-mcp/pull/1268))
- Worked examples for resources and prompts ([#1273](https://github.com/joshrotenberg/tower-mcp/pull/1273))
- Worked examples for tasks, auth, and the client ([#1274](https://github.com/joshrotenberg/tower-mcp/pull/1274))

### Features

- **resource:** Support RFC 6570 query expansion in template matching ([#1259](https://github.com/joshrotenberg/tower-mcp/pull/1259))
- **stdio:** Add an observable, bounded shutdown phase ([#1260](https://github.com/joshrotenberg/tower-mcp/pull/1260))
- **tasks:** Live task execution that keeps the handler future alive ([#1288](https://github.com/joshrotenberg/tower-mcp/pull/1288))
- **transport:** Add serve_with_shutdown to the transports that own a listener ([#1291](https://github.com/joshrotenberg/tower-mcp/pull/1291))
- **tool:** Expose RequestContext to live task handlers ([#1308](https://github.com/joshrotenberg/tower-mcp/pull/1308))
- **tasks:** Owner-aware task presence distinguishing expired from missing ([#1310](https://github.com/joshrotenberg/tower-mcp/pull/1310))
- **unix:** Serve on a caller-owned listener ([#1313](https://github.com/joshrotenberg/tower-mcp/pull/1313))
- **router:** Add configurable panic disclosure policy ([#1309](https://github.com/joshrotenberg/tower-mcp/pull/1309))
- **tasks:** Split require_input into park_input and PendingInput::wait ([#1322](https://github.com/joshrotenberg/tower-mcp/pull/1322))
- **tasks:** Let one tool serve a live task plus a synchronous/MRTR fallback (closes #1246) ([#1328](https://github.com/joshrotenberg/tower-mcp/pull/1328))
- **router:** Per-capability advertisement builders (closes #1338) ([#1356](https://github.com/joshrotenberg/tower-mcp/pull/1356))

### Miscellaneous Tasks

- Run doctests, and gate the guides that need features ([#1287](https://github.com/joshrotenberg/tower-mcp/pull/1287))
- Catch version-reference drift across the workspace ([#1290](https://github.com/joshrotenberg/tower-mcp/pull/1290))
- Teach the version-drift scanner to fix what it finds (closes #1339) ([#1357](https://github.com/joshrotenberg/tower-mcp/pull/1357))

### Refactor

- **router:** Move the inline test module into its own file ([#1263](https://github.com/joshrotenberg/tower-mcp/pull/1263))
- Move the remaining inline test modules out of their sources ([#1318](https://github.com/joshrotenberg/tower-mcp/pull/1318))
- **router:** Extract the task operations into a child module ([#1319](https://github.com/joshrotenberg/tower-mcp/pull/1319))
- **router:** Extract logging, subscriptions, and notifications ([#1320](https://github.com/joshrotenberg/tower-mcp/pull/1320))
- **router:** Move the task helpers beside the methods that use them ([#1321](https://github.com/joshrotenberg/tower-mcp/pull/1321))
- **auth:** Remove AuthConfig ([#1324](https://github.com/joshrotenberg/tower-mcp/pull/1324))
- **resource,prompt:** Make the handler traits crate-private ([#1325](https://github.com/joshrotenberg/tower-mcp/pull/1325))
- **http:** Split transport/http.rs (phase 3 of #1256) ([#1326](https://github.com/joshrotenberg/tower-mcp/pull/1326))
- **framing:** Extract the JSON-RPC inbound frame classification predicate ([#1346](https://github.com/joshrotenberg/tower-mcp/pull/1346))
- **resource:** Move the inline test modules to siblings ([#1256](https://github.com/joshrotenberg/tower-mcp/pull/1256)) ([#1359](https://github.com/joshrotenberg/tower-mcp/pull/1359))

### Testing

- Assert core stdio behaviours across every configuration ([#1262](https://github.com/joshrotenberg/tower-mcp/pull/1262))
- Adversarial input pass for request handling ([#1266](https://github.com/joshrotenberg/tower-mcp/pull/1266))
- Keep examples on the public API surface ([#1267](https://github.com/joshrotenberg/tower-mcp/pull/1267))
- **examples:** Guard the public-API surface, and show a layer feeding a handler ([#1316](https://github.com/joshrotenberg/tower-mcp/pull/1316))
- **transport:** Assert notification routing across the stdio matrix ([#1317](https://github.com/joshrotenberg/tower-mcp/pull/1317))
- Wait on the task transition instead of a fixed sleep in subscriptions_listen ([#1333](https://github.com/joshrotenberg/tower-mcp/pull/1333))
- **tasks:** Cross Tool/Resource/Prompt construction methods against every handler kind (closes #1340) ([#1345](https://github.com/joshrotenberg/tower-mcp/pull/1345))



## [0.21.1] - 2026-08-08

### Features

- **http,ws:** Bridge server-supplied request extensions into RequestContext ([#1243](https://github.com/joshrotenberg/tower-mcp/pull/1243))



## [0.21.0] - 2026-08-07

### Bug Fixes

- Re-export notification_channel from the crate root ([#1241](https://github.com/joshrotenberg/tower-mcp/pull/1241))

### Documentation

- Correct three claims that contradict the code ([#1235](https://github.com/joshrotenberg/tower-mcp/pull/1235))

### Features

- **router:** Add opt-in panic containment for tool handlers ([#1236](https://github.com/joshrotenberg/tower-mcp/pull/1236))
- **stdio:** Handle requests concurrently ([#1238](https://github.com/joshrotenberg/tower-mcp/pull/1238))

  Requests on a stdio connection now run on their own tasks, so a slow tool
  no longer blocks the rest of the connection. Responses consequently arrive
  in completion order rather than request order. JSON-RPC pairs a response to
  its request by id, so this is within spec, but code that assumed responses
  came back positionally needs to match by id. `StdioTransport::max_concurrent_requests(1)`
  restores the previous strictly serial handling.
- **router:** Add try_merge and conflicts for router composition ([#1239](https://github.com/joshrotenberg/tower-mcp/pull/1239))



## [0.20.1] - 2026-08-05

### Features

- **client:** Add a WebSocket client transport ([#1222](https://github.com/joshrotenberg/tower-mcp/pull/1222))



## [0.20.0] - 2026-08-05

### Bug Fixes

- **tasks:** Fail honestly when a task-capable tool asks for input ([#1209](https://github.com/joshrotenberg/tower-mcp/pull/1209))

### Documentation

- **context:** Explain why the final lifecycle has no client requester ([#1206](https://github.com/joshrotenberg/tower-mcp/pull/1206))

### Features

- **client:** Cancel an in-flight request when its caller drops ([#1210](https://github.com/joshrotenberg/tower-mcp/pull/1210))
- **tasks:** Resume a task whose handler asked for input ([#1211](https://github.com/joshrotenberg/tower-mcp/pull/1211))



## [0.19.0] - 2026-08-05

### Bug Fixes

- **tasks:** Apply tasks/update inputResponses on the stable lifecycle ([#1192](https://github.com/joshrotenberg/tower-mcp/pull/1192))

### Features

- **channel:** Support server-initiated requests in-process ([#1194](https://github.com/joshrotenberg/tower-mcp/pull/1194))
- **client:** Let a client request progress notifications ([#1195](https://github.com/joshrotenberg/tower-mcp/pull/1195))



## [0.18.2] - 2026-08-04

### Bug Fixes

- **proxy:** Stack repeated backend_layer calls instead of replacing ([#1176](https://github.com/joshrotenberg/tower-mcp/pull/1176))
- **client:** Fail initialize when notifications/initialized is not delivered ([#1177](https://github.com/joshrotenberg/tower-mcp/pull/1177))

### Features

- **protocol:** Enable 2026-07-28 by default on feature-compiled clients ([#1183](https://github.com/joshrotenberg/tower-mcp/pull/1183))
- **channel:** Apply Tower layers to the in-process transport ([#1184](https://github.com/joshrotenberg/tower-mcp/pull/1184))
- **transport:** Route subscriptions/listen through the middleware boundary ([#1185](https://github.com/joshrotenberg/tower-mcp/pull/1185))
- **transport:** Observe the terminal half of subscriptions/listen streams ([#1186](https://github.com/joshrotenberg/tower-mcp/pull/1186))



## [0.18.1] - 2026-08-04

### Bug Fixes

- **client:** Separate HTTP-only request path ([#1171](https://github.com/joshrotenberg/tower-mcp/pull/1171))

### Features

- **mcp-repl:** Import standard MCP server configs ([#1164](https://github.com/joshrotenberg/tower-mcp/pull/1164))
- **mcp-repl:** Add secure OAuth profiles ([#1166](https://github.com/joshrotenberg/tower-mcp/pull/1166))



## [0.18.0] - 2026-08-03

### Features

- **prompts:** Initialize dynamic catalogs lazily ([#1146](https://github.com/joshrotenberg/tower-mcp/pull/1146))
- **channel:** Support final subscriptions ([#1145](https://github.com/joshrotenberg/tower-mcp/pull/1145))
- **tasks:** Prepare task state before execution ([#1144](https://github.com/joshrotenberg/tower-mcp/pull/1144))



## [0.17.2] - 2026-08-02

### Bug Fixes

- **mcp-repl:** Redraw around child stderr ([#1139](https://github.com/joshrotenberg/tower-mcp/pull/1139))

### Features

- **mcp-repl:** Surface task status transitions ([#1140](https://github.com/joshrotenberg/tower-mcp/pull/1140))



## [0.17.1] - 2026-08-01

### Features

- **types:** Add JSON-RPC structural inspection ([#1130](https://github.com/joshrotenberg/tower-mcp/pull/1130))
- **types:** Add exact-revision MCP inspection ([#1132](https://github.com/joshrotenberg/tower-mcp/pull/1132))
- **runtime:** Enforce exact MCP inspection profiles ([#1133](https://github.com/joshrotenberg/tower-mcp/pull/1133))



## [0.17.0] - 2026-08-01

### Bug Fixes

- **oauth:** Conform reusable client flows to final spec ([#1121](https://github.com/joshrotenberg/tower-mcp/pull/1121))
- **oauth:** Harden resource server setup ([#1122](https://github.com/joshrotenberg/tower-mcp/pull/1122))

### Documentation

- **oauth:** Add end-to-end authorization guide ([#1125](https://github.com/joshrotenberg/tower-mcp/pull/1125))
- Complete public API rustdoc ([#1126](https://github.com/joshrotenberg/tower-mcp/pull/1126))
- Add task-oriented usage guides ([#1127](https://github.com/joshrotenberg/tower-mcp/pull/1127))
- Publish guides in rustdoc ([#1128](https://github.com/joshrotenberg/tower-mcp/pull/1128))

### Features

- **oauth:** Add cohesive authorization flow ([#1124](https://github.com/joshrotenberg/tower-mcp/pull/1124))

### Miscellaneous Tasks

- **conformance:** Align stable suites on current harness ([#1105](https://github.com/joshrotenberg/tower-mcp/pull/1105))

### Testing

- **interop:** Cover final protocol against rmcp ([#1109](https://github.com/joshrotenberg/tower-mcp/pull/1109))



## [0.16.1] - 2026-07-31

### Miscellaneous Tasks

- Prepare release hygiene ([#1098](https://github.com/joshrotenberg/tower-mcp/pull/1098))

### Testing

- Harden untrusted-input boundaries with fuzzing ([#1096](https://github.com/joshrotenberg/tower-mcp/pull/1096))



## [0.16.0] - 2026-07-31

### Bug Fixes

- **tasks:** Make final task creation server-directed ([#1095](https://github.com/joshrotenberg/tower-mcp/pull/1095))

### Documentation

- **tasks:** Document the task authorization model ([#1090](https://github.com/joshrotenberg/tower-mcp/pull/1090))

### Features

- **tasks:** Durable task state and input flow ([#1076](https://github.com/joshrotenberg/tower-mcp/pull/1076))
- **tasks:** Negotiate the final tasks extension ([#1078](https://github.com/joshrotenberg/tower-mcp/pull/1078))
- **tasks:** Dispatch the final task methods ([#1088](https://github.com/joshrotenberg/tower-mcp/pull/1088))
- **tasks:** Bind task operations to the authenticated principal ([#1089](https://github.com/joshrotenberg/tower-mcp/pull/1089))
- **client:** Add typed tasks/update API ([#1091](https://github.com/joshrotenberg/tower-mcp/pull/1091))
- **tasks:** Push notifications/tasks on state transitions ([#1092](https://github.com/joshrotenberg/tower-mcp/pull/1092))

### Testing

- Add coverage for the unix socket transport ([#1073](https://github.com/joshrotenberg/tower-mcp/pull/1073))
- Check each public feature combination ([#1094](https://github.com/joshrotenberg/tower-mcp/pull/1094))

### Build

- **deps:** Bump jsonwebtoken from 10.3.0 to 11.0.0 ([#1086](https://github.com/joshrotenberg/tower-mcp/pull/1086))



## [0.15.0] - 2026-07-30

### Bug Fixes

- **protocol:** Complete 2026 result envelopes ([#1047](https://github.com/joshrotenberg/tower-mcp/pull/1047))
- **http:** Enforce schema-defined MCP headers ([#1049](https://github.com/joshrotenberg/tower-mcp/pull/1049))
- **client:** Refresh stale tool schemas once ([#1054](https://github.com/joshrotenberg/tower-mcp/pull/1054))
- **tasks:** Withhold incomplete final advertisement ([#1058](https://github.com/joshrotenberg/tower-mcp/pull/1058))
- **http:** Associate client requests with originating POST ([#1063](https://github.com/joshrotenberg/tower-mcp/pull/1063))

### Documentation

- Reconcile versions, example count, and conformance figures ([#1030](https://github.com/joshrotenberg/tower-mcp/pull/1030))
- Note the 2026-07-28 removal of elicitation-complete correlation ([#1042](https://github.com/joshrotenberg/tower-mcp/pull/1042))
- Correct smaller RC-to-final doc drift (#1037 part D) ([#1043](https://github.com/joshrotenberg/tower-mcp/pull/1043))

### Features

- **types:** 2026-07-28 model surface (resultType, MRTR, subscriptions, meta split) ([#1016](https://github.com/joshrotenberg/tower-mcp/pull/1016))
- **mcp-repl:** Subscribe to resource updates ([#1025](https://github.com/joshrotenberg/tower-mcp/pull/1025))
- **types:** Align DiscoverResult with the final 2026-07-28 schema ([#1040](https://github.com/joshrotenberg/tower-mcp/pull/1040))
- **http:** Stamp server identity into _meta on 2026-07-28 responses ([#1041](https://github.com/joshrotenberg/tower-mcp/pull/1041))
- **protocol:** Add compile-time and runtime version policy ([#1046](https://github.com/joshrotenberg/tower-mcp/pull/1046))
- **server:** Implement final HTTP lifecycle ([#1048](https://github.com/joshrotenberg/tower-mcp/pull/1048))
- Implement final-protocol MRTR server support ([#1050](https://github.com/joshrotenberg/tower-mcp/pull/1050))
- **client:** Support final MCP lifecycle ([#1051](https://github.com/joshrotenberg/tower-mcp/pull/1051))
- **client:** Complete OAuth conformance ([#1052](https://github.com/joshrotenberg/tower-mcp/pull/1052))
- **client:** Honor final response cache hints ([#1053](https://github.com/joshrotenberg/tower-mcp/pull/1053))
- **client:** Support final protocol subscriptions ([#1056](https://github.com/joshrotenberg/tower-mcp/pull/1056))
- Validate MCP metadata and extension keys ([#1057](https://github.com/joshrotenberg/tower-mcp/pull/1057))
- **transports:** Support final protocol across JSON-RPC bindings ([#1059](https://github.com/joshrotenberg/tower-mcp/pull/1059))
- **stdio:** Support final subscriptions ([#1062](https://github.com/joshrotenberg/tower-mcp/pull/1062))
- **subscriptions:** Complete graceful server close ([#1064](https://github.com/joshrotenberg/tower-mcp/pull/1064))
- **mrtr:** Compose handler middleware ([#1065](https://github.com/joshrotenberg/tower-mcp/pull/1065))
- **client:** Add reusable OAuth registration policy ([#1066](https://github.com/joshrotenberg/tower-mcp/pull/1066))
- **client:** Add bounded OAuth scope escalation ([#1067](https://github.com/joshrotenberg/tower-mcp/pull/1067))
- **client:** Persist OAuth registrations by issuer ([#1068](https://github.com/joshrotenberg/tower-mcp/pull/1068))
- **extensions:** Add runtime negotiation ([#1069](https://github.com/joshrotenberg/tower-mcp/pull/1069))
- **apps:** Add typed MCP Apps server support ([#1070](https://github.com/joshrotenberg/tower-mcp/pull/1070))
- **protocol:** Stabilize 2026 version naming ([#1071](https://github.com/joshrotenberg/tower-mcp/pull/1071))
- **tasks:** Add exact SEP-2663 final wire types ([#1074](https://github.com/joshrotenberg/tower-mcp/pull/1074))

### Miscellaneous Tasks

- Add a draft-protocol client conformance job ([#1034](https://github.com/joshrotenberg/tower-mcp/pull/1034))
- **conformance:** Re-baseline draft suite against harness 0.2.0-alpha.10 ([#1039](https://github.com/joshrotenberg/tower-mcp/pull/1039))

### Testing

- Property tests for wire and state-machine boundaries ([#1035](https://github.com/joshrotenberg/tower-mcp/pull/1035))



## [0.14.0] - 2026-07-24

### Bug Fixes

- **client:** Wake the caller when a background HTTP POST fails ([#991](https://github.com/joshrotenberg/tower-mcp/pull/991))
- **client:** Bound the inline notification send so a stall cannot freeze the client ([#999](https://github.com/joshrotenberg/tower-mcp/pull/999))



## [0.13.1] - 2026-07-23

### Bug Fixes

- **client:** Await notification POSTs inline to preserve ordering ([#969](https://github.com/joshrotenberg/tower-mcp/pull/969))
- **client:** Report pre-session HTTP 404 as endpoint-not-found, not Session expired ([#984](https://github.com/joshrotenberg/tower-mcp/pull/984))

### Features

- **examples:** Mcp-repl, an interactive MCP client REPL ([#966](https://github.com/joshrotenberg/tower-mcp/pull/966))

### Testing

- **childproc:** Poll for exit instead of a fixed sleep ([#985](https://github.com/joshrotenberg/tower-mcp/pull/985))



## [0.13.0] - 2026-07-23

### Bug Fixes

- **stateless:** Realign 2026-07-28 wire constants with the current draft schema ([#954](https://github.com/joshrotenberg/tower-mcp/pull/954))
- Draft-conformance quick wins (caching hints, sep-2164 uri, progress delivery) ([#960](https://github.com/joshrotenberg/tower-mcp/pull/960))
- **transport:** Size limits, stateless disconnect cancellation, response-id leniency ([#963](https://github.com/joshrotenberg/tower-mcp/pull/963))

### Features

- **transport:** ChannelTransport notification delivery and concurrent requests ([#964](https://github.com/joshrotenberg/tower-mcp/pull/964))
- **client:** Task-augmented tool calls and a tasks API on McpClient ([#965](https://github.com/joshrotenberg/tower-mcp/pull/965))

### Miscellaneous Tasks

- **conformance:** Run the official 2026-07-28 draft conformance suite ([#958](https://github.com/joshrotenberg/tower-mcp/pull/958))

### Refactor

- **tasks:** Promote TaskStore to a pluggable trait ([#962](https://github.com/joshrotenberg/tower-mcp/pull/962))



## [0.12.3] - 2026-07-23

### Bug Fixes

- **extract:** Re-export schemars and add version-skew diagnostics ([#937](https://github.com/joshrotenberg/tower-mcp/pull/937))



## [0.12.2] - 2026-07-06

### Documentation

- Bump README install version to 0.12 and redirect root CHANGELOG ([#930](https://github.com/joshrotenberg/tower-mcp/pull/930))



## [0.12.1] - 2026-06-12

### Miscellaneous Tasks

- Update Cargo.toml dependencies



## [0.12.0] - 2026-06-03

### Features

- **http:** Add opt-in SSE response wrapping for rmcp compatibility (closes #900) ([#902](https://github.com/joshrotenberg/tower-mcp/pull/902))
- **http:** Enforce notifications/initialized before tool dispatch per MCP spec ([#901](https://github.com/joshrotenberg/tower-mcp/pull/901)) ([#903](https://github.com/joshrotenberg/tower-mcp/pull/903))



## [0.11.0] - 2026-06-02

### Bug Fixes

- **types:** Reconcile McpErrorCode against SEP-2575 canonical assignments ([#838](https://github.com/joshrotenberg/tower-mcp/pull/838))
- **types:** Use InvalidParams (-32602) for resource-not-found per SEP-2164 ([#841](https://github.com/joshrotenberg/tower-mcp/pull/841))

### Documentation

- Position conformance numbers prominently per SEP-2484 ([#840](https://github.com/joshrotenberg/tower-mcp/pull/840))
- **examples:** Add axum embedding guide example ([#842](https://github.com/joshrotenberg/tower-mcp/pull/842))
- Update lib.rs and README for 2026-07-28 stateless protocol (#858, #871) ([#886](https://github.com/joshrotenberg/tower-mcp/pull/886))
- Module-level docs for stateless transport, context, and types (#860, #864, #867, #874) ([#889](https://github.com/joshrotenberg/tower-mcp/pull/889))
- Update README version strings to 0.11 ([#897](https://github.com/joshrotenberg/tower-mcp/pull/897))

### Features

- **types,router:** Wire server/discover RPC end-to-end per SEP-2575 ([#829](https://github.com/joshrotenberg/tower-mcp/pull/829))
- **types:** TTL on list results (SEP-2549) + deprecation metadata (SEP-2577/2596) ([#826](https://github.com/joshrotenberg/tower-mcp/pull/826))
- **oauth-client:** Validate iss parameter on authorization callback per SEP-2468 ([#835](https://github.com/joshrotenberg/tower-mcp/pull/835))
- **tool:** Add input_schema(Value) setter on ToolBuilder ([#837](https://github.com/joshrotenberg/tower-mcp/pull/837))
- **http:** Return spec-shape UnsupportedProtocolVersion per SEP-2575 ([#839](https://github.com/joshrotenberg/tower-mcp/pull/839))
- **session-store:** Populate client_info and client_capabilities on initialize ([#843](https://github.com/joshrotenberg/tower-mcp/pull/843))
- **stateless:** Migrate StatelessRequestMeta to FINAL SEP-2575 keys ([#844](https://github.com/joshrotenberg/tower-mcp/pull/844))
- **http,context:** Thread SEP-2575 per-request _meta through RequestContext ([#847](https://github.com/joshrotenberg/tower-mcp/pull/847))
- **tasks:** Repackage as io.modelcontextprotocol/tasks extension per SEP-2663 ([#846](https://github.com/joshrotenberg/tower-mcp/pull/846))
- **http:** SEP-2243 HTTP standardization headers ([#845](https://github.com/joshrotenberg/tower-mcp/pull/845))
- **http:** Add messages/listen SSE streaming endpoint (#814 chunk 4) ([#852](https://github.com/joshrotenberg/tower-mcp/pull/852))
- **http:** Version-gated stateless mode for 2026-07-28 protocol (#814 chunk 5) ([#853](https://github.com/joshrotenberg/tower-mcp/pull/853))
- **examples:** Add server/discover walkthrough example ([#884](https://github.com/joshrotenberg/tower-mcp/pull/884)) ([#896](https://github.com/joshrotenberg/tower-mcp/pull/896))
- **examples:** Add stateless HTTP client example for 2026-07-28 protocol ([#881](https://github.com/joshrotenberg/tower-mcp/pull/881)) ([#894](https://github.com/joshrotenberg/tower-mcp/pull/894))

### Testing

- **types:** Add wire-format assertion helpers for JSON-RPC ([#808](https://github.com/joshrotenberg/tower-mcp/pull/808))
- Lock down JSON-RPC parse-error wire format for stdio and http ([#812](https://github.com/joshrotenberg/tower-mcp/pull/812))
- Audit full JSON Schema 2020-12 support per SEP-2106 ([#833](https://github.com/joshrotenberg/tower-mcp/pull/833))
- **stdio:** Expose run_with_streams to enable end-to-end loop tests ([#836](https://github.com/joshrotenberg/tower-mcp/pull/836))
- **http:** Add stateless transport coverage for tools/list, notifications, and missing Mcp-Method ([#890](https://github.com/joshrotenberg/tower-mcp/pull/890))
- **http:** Add messages/listen session-negotiated and id-echo tests (#861, #863) ([#892](https://github.com/joshrotenberg/tower-mcp/pull/892))
- Add server/discover versions, per-request meta, router dispatch, and UnsupportedProtocolVersion tests (#866, #869, #872, #875) ([#893](https://github.com/joshrotenberg/tower-mcp/pull/893))
- **conformance:** Add TTL, deprecation metadata, and tasks extension coverage (closes #873) ([#895](https://github.com/joshrotenberg/tower-mcp/pull/895))



## [0.10.1] - 2026-05-15

### Bug Fixes

- **client:** Use match guard for OAuth error_description fallback ([#794](https://github.com/joshrotenberg/tower-mcp/pull/794))
- **stdio:** Bidi transport closes on parse error; strip UTF-8 BOM ([#797](https://github.com/joshrotenberg/tower-mcp/pull/797))

### Documentation

- Production deployment guide ([#780](https://github.com/joshrotenberg/tower-mcp/pull/780))

### Features

- Unix Domain Socket transport ([#773](https://github.com/joshrotenberg/tower-mcp/pull/773))
- Pluggable SessionStore for horizontal scaling ([#778](https://github.com/joshrotenberg/tower-mcp/pull/778))
- **event-store:** Pluggable SSE event store for stream resumption ([#779](https://github.com/joshrotenberg/tower-mcp/pull/779))
- **session:** Restore unknown sessions from SessionStore + auto-reinitialize ([#782](https://github.com/joshrotenberg/tower-mcp/pull/782))
- **context:** Typed helpers for server-originated tasks/* (SEP-1686) ([#793](https://github.com/joshrotenberg/tower-mcp/pull/793))
- **router:** Reversible tool/resource/prompt disable/enable ([#792](https://github.com/joshrotenberg/tower-mcp/pull/792))
- **http:** Host header validation with :authority fallback and rejection logging ([#798](https://github.com/joshrotenberg/tower-mcp/pull/798))
- **http:** Allow external NotificationSender via with_notifications ([#801](https://github.com/joshrotenberg/tower-mcp/pull/801))

### Testing

- Close critical test coverage gaps ([#757](https://github.com/joshrotenberg/tower-mcp/pull/757)) ([#766](https://github.com/joshrotenberg/tower-mcp/pull/766))



## [0.10.0] - 2026-03-26

### Documentation

- Fix remaining 0.8 version reference in README ([#759](https://github.com/joshrotenberg/tower-mcp/pull/759))

### Features

- Default to optional sessions for HTTP transport ([#761](https://github.com/joshrotenberg/tower-mcp/pull/761))
- HTTP client session expiry detection and automatic recovery ([#764](https://github.com/joshrotenberg/tower-mcp/pull/764))
- OAuth 2.0 Authorization Code grant with PKCE for HTTP client ([#765](https://github.com/joshrotenberg/tower-mcp/pull/765))



## [0.9.2] - 2026-03-25

### Documentation

- Update all top-level docs for v0.9 and example reorganization ([#756](https://github.com/joshrotenberg/tower-mcp/pull/756))

### Features

- WebSocket spec compliance, stateless mode, and resource/prompt context ([#751](https://github.com/joshrotenberg/tower-mcp/pull/751))
- SEP-1442 stateless HTTP transport ([#753](https://github.com/joshrotenberg/tower-mcp/pull/753))

### Refactor

- Consolidate examples from 27 to 23 ([#755](https://github.com/joshrotenberg/tower-mcp/pull/755))

### Testing

- Close critical test coverage gaps ([#758](https://github.com/joshrotenberg/tower-mcp/pull/758))



## [0.9.1] - 2026-03-19

### Features

- Add optional_sessions() to HttpTransport for client compatibility ([#743](https://github.com/joshrotenberg/tower-mcp/pull/743))



## [0.9.0] - 2026-03-18

### Features

- Replace simple CircuitBreakerLayer with tower-resilience re-exports ([#740](https://github.com/joshrotenberg/tower-mcp/pull/740))



## [0.8.8] - 2026-03-17

### Features

- Derive Serialize/Deserialize on RouterResponse and inner types ([#735](https://github.com/joshrotenberg/tower-mcp/pull/735))
- Add list_sessions() and terminate_session() to SessionHandle ([#736](https://github.com/joshrotenberg/tower-mcp/pull/736))



## [0.8.7] - 2026-03-16

### Features

- Add McpProxy::remove_backend(), replace_backend(), backend_namespaces() ([#730](https://github.com/joshrotenberg/tower-mcp/pull/730))



## [0.8.6] - 2026-03-16

### Documentation

- Update README, lib.rs, and AGENTS.md for accuracy and completeness ([#726](https://github.com/joshrotenberg/tower-mcp/pull/726))
- Add missing examples and register all examples in Cargo.toml ([#728](https://github.com/joshrotenberg/tower-mcp/pull/728))



## [0.8.5] - 2026-03-16

### Features

- Add request rewrite helpers and response error checking ([#707](https://github.com/joshrotenberg/tower-mcp/pull/707))

### Testing

- Add Send+Sync assertions for McpProxy ([#705](https://github.com/joshrotenberg/tower-mcp/pull/705))



## [0.8.4] - 2026-03-09

### Features

- Add built-in tool call logging to McpRouter ([#700](https://github.com/joshrotenberg/tower-mcp/pull/700))



## [0.8.3] - 2026-03-07

### Features

- Add StdioClientTransport::spawn_command for custom Command config ([#624](https://github.com/joshrotenberg/tower-mcp/pull/624))
- Add HttpTransport::from_service() for generic service support ([#626](https://github.com/joshrotenberg/tower-mcp/pull/626))
- Expose session count via SessionHandle from HttpTransport ([#629](https://github.com/joshrotenberg/tower-mcp/pull/629))
- Add dynamic backend addition to McpProxy ([#630](https://github.com/joshrotenberg/tower-mcp/pull/630))



## [0.8.2] - 2026-03-07

### Bug Fixes

- Proxy improvements -- error visibility, poll_ready, instructions, docs ([#614](https://github.com/joshrotenberg/tower-mcp/pull/614))
- Make compile_uri_template fallible, add try_handler ([#619](https://github.com/joshrotenberg/tower-mcp/pull/619))

### Documentation

- Pre-release documentation fixes ([#621](https://github.com/joshrotenberg/tower-mcp/pull/621))

### Features

- MCP proxy for multi-server aggregation ([#600](https://github.com/joshrotenberg/tower-mcp/pull/600))
- Optional proc macros for tools, prompts, and resources ([#613](https://github.com/joshrotenberg/tower-mcp/pull/613))
- Dynamic prompt registry and skill-to-prompt example ([#615](https://github.com/joshrotenberg/tower-mcp/pull/615))
- Dynamic resource and resource template registries ([#616](https://github.com/joshrotenberg/tower-mcp/pull/616))
- Add AuditLayer middleware for structured audit logging ([#618](https://github.com/joshrotenberg/tower-mcp/pull/618))



## [0.8.1] - 2026-03-06

### Bug Fixes

- Use oneshot() to ensure poll_ready before call in JsonRpcService ([#598](https://github.com/joshrotenberg/tower-mcp/pull/598))

### Features

- Add client handler and sampling server examples ([#589](https://github.com/joshrotenberg/tower-mcp/pull/589))
- Add OAuth client example ([#590](https://github.com/joshrotenberg/tower-mcp/pull/590))



## [0.8.0] - 2026-03-06

### Bug Fixes

- Return input validation errors as tool results (SEP-1303) ([#575](https://github.com/joshrotenberg/tower-mcp/pull/575))
- Ensure tool input schemas always have "type": "object" ([#587](https://github.com/joshrotenberg/tower-mcp/pull/587))

### Documentation

- Add tower-mcp-types section to README ([#483](https://github.com/joshrotenberg/tower-mcp/pull/483))
- Restructure README to highlight key differentiators ([#485](https://github.com/joshrotenberg/tower-mcp/pull/485))
- Add .title() to examples and expand doc comment ([#522](https://github.com/joshrotenberg/tower-mcp/pull/522))
- Add missing doc comments for all public API items ([#586](https://github.com/joshrotenberg/tower-mcp/pull/586))

### Features

- Add MCP conformance client and fix HTTP client SSE handling ([#577](https://github.com/joshrotenberg/tower-mcp/pull/577))
- 100% MCP client conformance (265/265) ([#579](https://github.com/joshrotenberg/tower-mcp/pull/579))
- Inject tool annotations into request extensions for middleware ([#588](https://github.com/joshrotenberg/tower-mcp/pull/588))

### Refactor

- Move to standard workspace layout with crates/ directory ([#552](https://github.com/joshrotenberg/tower-mcp/pull/552))
- Hide internal types and tighten pub visibility ([#581](https://github.com/joshrotenberg/tower-mcp/pull/581))


