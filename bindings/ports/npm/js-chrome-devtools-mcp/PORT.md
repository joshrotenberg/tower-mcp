# js-chrome-devtools-mcp

Port of `chrome-devtools-mcp` 1.17.0 (npm tarball, https://github.com/ChromeDevTools/chrome-devtools-mcp;
BSD-3-Clause, `LICENSE` kept) from `@modelcontextprotocol/sdk` 2.x (compiled into `third_party/index.js`) to
`@tower-mcp/server/v2`.

**Verdict: fail (165 of 166 requests match).** `tools/list` differs: the server lists every tool with
`annotations.category` (38 tools) and six with `annotations.conditions`, and the engine's typed
`ToolAnnotations` drops members it does not know. That needs the engine (`bindings/ENGINE_PROPOSALS.md`,
"What the bundled browser servers needed"); it is not worked around and not waived.

The package ships compiled JavaScript with its dependencies bundled, so the port is a patch: the import of
`McpServer`, `ProtocolError` and `ProtocolErrorCode` in `src/index.js` and of `StdioServerTransport` in
`src/bin/chrome-devtools-mcp-main.js` come from the binding instead of the bundle.

Lines changed: +2 -2 (total 4; original 89601 lines, port 89601 lines)

## Running

`./apply.sh` writes the runnable port to the git-ignored `bindings/ports/upstream/_work/js-chrome-devtools-mcp-port/`
(a patched copy of the server package, a copy of the binding; run it again after the binding changes).
The bundle still contains the SDK classes (other code in `third_party/index.js` is used), but the two
patched imports were the only places the server took `McpServer` and the stdio transport from.

Needs the system Chrome. Entries: `--headless --isolated --no-usage-statistics --chrome-arg=--no-sandbox`,
`CHROME_DEVTOOLS_MCP_NO_UPDATE_CHECKS=1`.

`python3 bindings/ports/replay/replay.py check-port bindings/ports/npm/js-chrome-devtools-mcp` (about 5 minutes)

## Cases

All 38 tools have hand-written cases with at least one successful valid call (the harness cannot guess page
ids and snapshot uids) and invalid calls. `fixture/` holds two pages, a file to upload and a script; the
pages are opened by `file:` URL. The opening sequence opens the page and takes the snapshot the uids come
from. No network, no credentials.

## What the binding needed

- `Server.projectCallToolResult` of SDK 2.x, and the 2.x `McpServer` building a 2.x `Server`.
- `oninitialized` when the client's `notifications/initialized` arrives (the server asks for `roots/list`
  there), not at the next request: `bindings/core/src/stdio_gate.rs`.
- A `roots/list` request without a `params` member, as the SDK writes it.

## Rules

`rules.json` is empty.
