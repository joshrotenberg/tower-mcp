# js-letoribo-mcp-graphql-enhanced

Port of `@letoribo/mcp-graphql-enhanced` 5.5.1 (https://github.com/letoribo/mcp-graphql-enhanced, gitHead
`84b04ed8fc`, MIT, `LICENSE` kept) from `@modelcontextprotocol/sdk` 1.32.3 `McpServer` to
`@tower-mcp/server/sdk`.

The package is published as `tsc` output (`dist/`, CommonJS, 4,021 lines), so the port is kept as `port.patch`
against the published package: the two `require("@modelcontextprotocol/sdk/server/...")` lines of
`dist/index.js` (`McpServer` + `ResourceTemplate`, `StdioServerTransport`). The TypeScript source was not rebuilt.

Lines changed: +2 -2 (total 4; original 4021 lines, port 4021 lines)

## Running

`./apply.sh` writes the runnable port to `bindings/ports/upstream/_work/js-letoribo-mcp-graphql-enhanced-port/`
(git-ignored): `dist/` and `package.json` copied and patched, and a `node_modules` that links the upstream
install's packages (without `@modelcontextprotocol`; the SDK is not resolvable from the port:
`MODULE_NOT_FOUND`) and the binding.

`python3 bindings/ports/replay/replay.py check-port bindings/ports/npm/js-letoribo-mcp-graphql-enhanced`

Both entries start through `launch.cjs`, which first serves a small GraphQL API (countries and continents) on
`127.0.0.1:8821` in the same process and then loads the server's own entry; `ENDPOINT` points at it. This
replaces the public `countries.trevorblades.com` API the manifest staged, so no call leaves the machine.
TCP port 8821 must be free.

## Cases

3 tools, 1 resource, 2 resource templates, 1 prompt.

- `query-graphql`: queries, variables, per-call headers, `validateOnly` (valid and invalid), a mutation
  (refused: `ALLOW_MUTATIONS` is off), a subscription document (refused), variables that are not JSON.
- `introspect-schema`: overview, type names, depth, filter, unknown type, depth out of range.
- `subscribe-graphql`: `list`, `poll` / `unsubscribe` of an unknown id, `subscribe` without a query and with a
  non-subscription document, and one real `subscribe` (the answer carries an id built from the clock, which
  the two recordings of the original show as unstable; its `notifications/resources/list_changed` is
  compared). The fixture API has no WebSocket side, so no subscription event is ever delivered: `wait`,
  `poll` on a live subscription and `notifications/resources/updated` are NOT covered.
- Left out on purpose: a query for a field the schema lacks. The server's error text for it ends with its own
  stack location (`... (at <install dir>/dist/index.js:691:23)`), and the port is installed in another
  directory, so that one answer differs by the directory name only. The same condition is covered through
  `validateOnly`.

No credentials. HTTP mode (`ENABLE_HTTP`, the server's own `node:http` listener with GraphiQL) is not exercised.

## Rules

`rules.json` is empty.
