# @modelcontextprotocol/server-pdf on @tower-mcp/server

Origin: npm `@modelcontextprotocol/server-pdf` 2.2.0 (repository
https://github.com/modelcontextprotocol/ext-apps, `examples/pdf-server`, checkout
`7ddbd2d16feb3ed9150b58e02dbc19bb36f069b0`), built on `@modelcontextprotocol/server` 2.3.1.
Licence: see `LICENSE` (the file of the upstream repository, unchanged).

What is ported: the TypeScript source. The published `dist/index.js` and `dist/server.js` are bun bundles with
the SDK compiled in, so there are no imports to change in them. The staged source of the same version is
bundled the way the package's own `build` script does it (`bun build`, same three steps), with the binding kept
external. The viewer page `dist/mcp-app.html` (a vite build of the browser side, which does not touch the
server SDK) is taken from the published package as it is.

The original that is recorded is the published package (`dist/index.js --stdio`); line counts are of the
source tree (`examples/pdf-server`), which is over 16,000 lines, so the port is kept as a patch: `port.patch`
against that tree, and `apply.sh` builds the runnable port in
`bindings/ports/upstream/_work/js-modelcontextprotocol-server-pdf-port` (git-ignored). `apply.sh` needs `bun`.

Lines changed: +5 -5 (total 10; original 16537 lines, port 16537 lines)

| File | Change |
|---|---|
| `main.ts` | `@modelcontextprotocol/express` -> `@tower-mcp/server/v2/express`, `@modelcontextprotocol/node` -> `@tower-mcp/server/v2/node`, `@modelcontextprotocol/server` -> `@tower-mcp/server/v2`, `@modelcontextprotocol/server/stdio` -> `@tower-mcp/server/v2/stdio` |
| `server.ts` | `@modelcontextprotocol/server` -> `@tower-mcp/server/v2` |

`@modelcontextprotocol/ext-apps/server` is kept: it is not the SDK but four small helpers of the MCP Apps
extension (`registerAppTool`, `registerAppResource`, two constants) that call `registerTool` /
`registerResource` on whatever server they are handed, and it imports nothing.

## Running

    bindings/ports/npm/js-modelcontextprotocol-server-pdf/apply.sh
    python3 bindings/ports/replay/replay.py check-port bindings/ports/npm/js-modelcontextprotocol-server-pdf

Both sides run over stdio with the run's copy of `fixture/sample.pdf` (a two-page PDF written for this port)
as the one file given on the command line.

## Checked

- Replay (`cases.json`): every list method; all 9 tools with the generated valid and invalid calls, and
  hand-written calls for the five that do something without a viewer attached: `read_pdf_bytes` (whole file,
  a range, a missing file, a path outside the allowed directory), `display_pdf` (the local file at a page, a
  missing file), `interact` (single commands, a batch, a refused one), `poll_pdf_commands` (the four commands
  the calls before queued) and `save_pdf` (allowed and refused); the viewer resource (4 MB of HTML, compared
  whole); unknown tool / resource / prompt.
- The `roots/list` request the server sends after the handshake is compared (it is sent without `params`).
- Outside the harness, original and port side by side, equal streams: a client without roots, and a client
  whose root adds a directory the server then reads a PDF from.
- The port's bundles contain no SDK code and load none at run time: no `node_modules/@modelcontextprotocol/`
  path other than `ext-apps` is among the modules bun bundled (the published bundles carry `server`, `core`,
  `node`, `express`), and a `node --import` preload that records every module loaded sees none of the SDK.

Compared by shape only, because two runs of the original differ (the harness marks them itself): the random
`viewUUID` of `display_pdf` and one `save_pdf` answer.

## Not verified

- `submit_page_data`, `submit_save_data` and `submit_viewer_state` answer a request the viewer page makes
  while an `interact` call waits for it; without a viewer only their "no pending request" answer is reachable.
  The `interact` actions that wait for the viewer (`get_text`, `get_screenshot`, `get_viewer_state`, `save_as`)
  were not called for the same reason.
- Remote PDFs (`https:` URLs, arXiv): no network in the test; only the refusal of a plain `http:` URL.
- `display_pdf` with `elicit_form_inputs` on a PDF with form fields (the fixture has none).

## What the binding needed

- `listRoots()` sends no `params`, and the stdio gate leaves `"params":null` out also when the line reaches it
  with its newline (`bindings/core/src/stdio_gate.rs`).
- `createMcpExpressApp` exists as a name (see below).

## Differences that remain

- `initialize` answers `capabilities.resources.subscribe: false`, where the original leaves the member out.
- `notifications/roots/list_changed` from the client does not make the port ask for the roots again (a limit
  of the binding's SDK surface).

## Not ported

- The HTTP mode (the default without `--stdio`): `main.ts` builds an Express app with the SDK's
  `createMcpExpressApp` and a transport per request, which the binding does not have (the engine listens
  itself). The code is carried with its imports changed and fails when that mode is started. Not replayed.

## rules.json

Empty.
