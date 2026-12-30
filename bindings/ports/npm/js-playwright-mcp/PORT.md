# js-playwright-mcp

Port of `@playwright/mcp` 0.0.88 with `playwright-core` 1.67.0-alpha-2026-12-17 (npm tarballs,
https://github.com/microsoft/playwright-mcp and https://github.com/microsoft/playwright; Apache-2.0,
`LICENSE` and playwright-core's `NOTICE` kept) from `@modelcontextprotocol/sdk` (compiled into
`playwright-core/lib/utilsBundle.js`) to `@tower-mcp/server/sdk`, for the stdio server.

`@playwright/mcp` is a 30-line command; the MCP server is `packages/playwright-core/src/tools/utils/mcp/server.ts`
inside `playwright-core/lib/coreBundle.js`. The port is a patch of that file: `createServer` and `connect`
take the low-level `Server` class as a last argument (default: the bundled one), and the stdio branch of
`start` passes the binding's `Server` and uses its `StdioServerTransport`.

Lines changed: +7 -6 (total 13; original 183007 lines, port 183008 lines)

(The line count is all of `playwright-core/lib`; `coreBundle.js` alone is 79,932 lines.)

## Not ported

`--port` (Streamable HTTP and legacy SSE on Playwright's own HTTP server), `createConnection` (the
programmatic API) and the extension relay keep using the bundled SDK. Only the stdio server, the default and
what the replay drives, runs on the binding.

## Running

`./apply.sh` writes the runnable port to the git-ignored `bindings/ports/upstream/_work/js-playwright-mcp-port/`
(a patched copy of `playwright-core`, an unchanged copy of `@playwright/mcp` so that its `cli.js` loads
that copy, a link to `playwright`, a copy of the binding; run it again after the binding changes). The SDK is inside `utilsBundle.js`, so its absence
from `node_modules` proves nothing: with `Server` and `StdioServerTransport` of the server module replaced by
classes whose constructors throw, the replay still passed 136/136 (a one-off check, not part of `port.patch`).

Needs the system Chrome. Entries: `--headless --isolated --browser chrome --no-sandbox
--allow-unrestricted-file-access` (the last one so that the fixture pages can be opened by `file:` URL), a
temporary `HOME`.

`python3 bindings/ports/replay/replay.py check-port bindings/ports/npm/js-playwright-mcp` (about 3 minutes)

## Cases

All 25 tools have hand-written cases with at least one successful valid call (refs come from a snapshot) and
invalid calls. The opening sequence of 39 calls works through the fixture page: click, type, select, fill a
form, drag, a dialog, a file chooser, tabs, screenshots. `browser_close` then closes the browser and the
remaining cases run in a second one. The server asks the client for `roots/list` on the first tool call; the
harness answers with the fixture directory. No network, no credentials.

File names with timestamps and timings make 26 answers differ between the two recordings of the original;
the harness compares those without the unstable parts.

## Rules

`rules.json` is empty.
