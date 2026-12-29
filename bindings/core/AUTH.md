# Authentication (`http.auth`)

The engine authenticates callers of the HTTP transport. A request without an
acceptable credential is answered `401` with a `WWW-Authenticate` challenge
before the body is parsed; no handler runs for it. Handlers only read who the
caller is.

Authentication is one HTTP option, `auth`, passed where the other HTTP options
go. Keys inside it are camelCase; snake_case is accepted too.

```python
server.run(port=8000, auth={"type": "bearer", "tokens": [{"env": "MCP_TOKEN"}]})
```

```js
await server.listen({ port: 8000, auth: { type: 'bearer', tokens: [{ env: 'MCP_TOKEN' }] } })
```

A mistake in `auth` (an unknown key, a missing key source, an unset environment
variable) is an error when the server is built. A JWKS endpoint that cannot be
fetched stops the server when it starts to serve. Neither leaves a server
running without authentication. `auth` applies to HTTP only; stdio has none.

Any secret may be written as `{"env": "NAME"}` and is then read from that
environment variable at start.

## Modes

### `bearer`: static bearer tokens

```json
{"type": "bearer", "tokens": [
  "a-long-random-token",
  {"env": "CI_TOKEN"},
  {"token": {"env": "ALICE_TOKEN"}, "subject": "alice", "scopes": ["read"], "claims": {"team": "core"}}
]}
```

Sent as `Authorization: Bearer <token>`. A token given without `subject` gets
`bearer-token-N` (its position in the list). Tokens are compared in constant
time. Challenge: `WWW-Authenticate: Bearer`, with `error="invalid_token"` for a
token that is not accepted.

### `apiKey`: static keys in a header

```json
{"type": "apiKey", "header": "X-Api-Key", "keys": ["k1", {"key": "k2", "subject": "billing", "scopes": ["read"]}]}
```

`header` defaults to `X-Api-Key`. The header value is the key, optionally
written `ApiKey <key>` or `Bearer <key>`. Challenge:
`WWW-Authenticate: ApiKey header="x-api-key"`.

### `jwt`: JWT bearer tokens

```json
{"type": "jwt", "issuer": "https://auth.example.com", "audience": "https://mcp.example.com/mcp",
 "jwksUrl": "https://auth.example.com/.well-known/jwks.json",
 "requiredScopes": ["mcp:read"], "toolScopes": {"delete_user": ["mcp:admin"]}}
```

| Key | Meaning |
| --- | --- |
| `jwksUrl` / `publicKeyPem` / `secret` | The key source; exactly one. JWKS keys are fetched at start, cached, and refreshed when they expire or an unknown `kid` arrives. `publicKeyPem` is an RSA or EC public key; `secret` is an HMAC secret. |
| `issuer` | Required `iss`. A token without `iss` is refused. |
| `audience` | Required `aud` (a string or an array containing it). A token without `aud` is refused. |
| `algorithms` | Accepted `alg` values. Default: `HS256` for `secret`, `RS256` or `ES256` for `publicKeyPem`, each key's own for `jwksUrl`. |
| `requiredScopes` | Scopes (from the `scope` claim) every request needs. |
| `toolScopes` | Extra scopes per tool name. |

Set `issuer` and `audience`: without them any token the key verifies is
accepted. `exp` is checked when present (60 seconds of leeway); a token without
`exp` does not expire, as in the engine.

### `oauth`: OAuth 2.1 protected resource (MCP authorization)

```json
{"type": "oauth", "resource": "https://mcp.example.com/mcp",
 "authorizationServers": ["https://auth.example.com"],
 "issuer": "https://auth.example.com",
 "jwksUrl": "https://auth.example.com/.well-known/jwks.json",
 "requiredScopes": ["mcp:read"]}
```

The `jwt` keys, plus:

| Key | Meaning |
| --- | --- |
| `resource` | The URL clients use to reach the server. Tokens must name it in `aud` (RFC 8707); `audience` is not used. May be omitted on loopback, where it is `http://<host>:<port><path>`. |
| `authorizationServers` | Issuer URLs of the authorization servers. Required. |
| `scopesSupported` | Scopes to advertise. Default: those in `requiredScopes` and `toolScopes`. |
| `resourceDocumentation` | Documentation URL for the metadata. |

The server serves RFC 9728 Protected Resource Metadata, without a credential,
at `/.well-known/oauth-protected-resource<path of resource>` (for the example:
`/.well-known/oauth-protected-resource/mcp`), and its challenges carry
`resource_metadata="<that URL>"` so a client can find the authorization server.

## Responses

| Case | Status | `WWW-Authenticate` |
| --- | --- | --- |
| No credential | 401 | `Bearer` (`oauth`: `Bearer resource_metadata="..."`) |
| Bad, expired, wrong issuer or audience | 401 | `... error="invalid_token", error_description="..."` |
| Valid, `requiredScopes` not met | 403 | `... error="insufficient_scope", scope="..."` |
| Valid, a tool's `toolScopes` not met | 200 | JSON-RPC error `-32007` for that call |

## In handlers

`ctx.auth` (context operation `auth`) is `null` without authentication,
otherwise:

```json
{"subject": "alice", "client_id": null, "scopes": ["read"], "token_type": "jwt",
 "claims": {"sub": "alice", "iss": "...", "aud": "...", "exp": 1790000000, "scope": "read", "tenant": "acme"}}
```

`token_type` is the mode: `bearer`, `apiKey`, `jwt` or `oauth`. The credential
itself is never exposed.

## Sessions and tasks

A session belongs to the `subject` that opened it. A request that names the
session with another subject's credential, or with none, is answered like an
unknown session (`404`, or `401` with no credential) and cannot end it either.
Tasks are bound to their creator the same way. Tokens without a `sub` claim
share one anonymous principal, so have the authorization server issue `sub`.
