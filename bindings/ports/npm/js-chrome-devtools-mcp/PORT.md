# js-chrome-devtools-mcp

Port of `chrome-devtools-mcp` 1.17.0 (npm tarball, https://github.com/ChromeDevTools/chrome-devtools-mcp;
BSD-3-Clause, `LICENSE` kept) from `@modelcontextprotocol/sdk` 2.x (compiled into `third_party/index.js`) to
`@tower-mcp/server/v2`.

**Verdict: pass (166 of 166 requests match).**

The package ships compiled JavaScript with its dependencies bundled, so the port is a patch: the import of
`McpServer`, `ProtocolError` and `ProtocolErrorCode` in `src/index.js` and of `StdioServerTransport` in
`src/bin/chrome-devtools-mcp-main.js` come from the binding instead of the bundle.

Lines changed: +2 -2 (total 4; original 89601 lines, port 89601 lines)

## Running

`./apply.sh` writes the runnable port to the git-ignored `bindings/ports/upstream/_work/js-chrome-devtools-mcp-port/`
(a patched copy of the server package, a copy of the binding; the entry's `prepare` step brings that copy up to date before every start, so a rebuild needs no rerun).
The bundle still contains the SDK classes (other code in `third_party/index.js` is used), so its absence
from `node_modules` proves nothing: with the constructors of the bundle's `McpServer`, `Server`, its
`Protocol` base, `StdioServerTransport`, the per-request HTTP transport and `serveStdio` made to throw, the
replay still passed 166/166 (a one-off check, not part of `port.patch`). `ToolHandler.js` keeps taking the
`ProtocolError` class and its codes from the bundle (an error type, not a server; the binding goes by its
`code`).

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
- `annotations.category` (all 38 tools) and `annotations.conditions` (6) in `tools/list`. The engine's
  typed `ToolAnnotations` drops members it does not know; `bindings/core/src/annotations_extra.rs` carries
  them through the engine in the definition's `_meta` and puts them back in the message that is written
  (stdio and HTTP).

## Rules

`rules.json` is empty.
