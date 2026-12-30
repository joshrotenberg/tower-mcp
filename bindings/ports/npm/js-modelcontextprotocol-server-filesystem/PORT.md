# @modelcontextprotocol/server-filesystem on @tower-mcp/server

Origin: npm `@modelcontextprotocol/server-filesystem` 2.6.0 (repository
https://github.com/modelcontextprotocol/servers, `src/filesystem`), built on `@modelcontextprotocol/server` 2.6.0.
Licence: see `LICENSE` (the upstream file, unchanged).

What is ported: the compiled entry. The package publishes only `dist/*.js` (plain, unbundled ES modules); no
TypeScript source was staged. The package is 5,827 lines, so the port is kept as a patch: `port.patch` is the
unified diff against the published `dist/` (as `server/`), and `apply.sh` builds the runnable port in
`bindings/ports/upstream/_work/js-modelcontextprotocol-server-filesystem-port` (git-ignored).

Lines changed: +6 -6 (total 12; original 5827 lines, port 5827 lines)

| File | Change |
|---|---|
| `server/index.js` | `@modelcontextprotocol/server/stdio` -> `@tower-mcp/server/v2/stdio` |
| `server/server.js`, `server/confirm-delete.js`, `server/file-resources.js` | `@modelcontextprotocol/server` -> `@tower-mcp/server/v2` |
| `server/http.js` | `@modelcontextprotocol/server` -> `@tower-mcp/server/v2`, `@modelcontextprotocol/node` -> `@tower-mcp/server/v2/node` |
| the other 13 files | none |

## Running

    bindings/ports/npm/js-modelcontextprotocol-server-filesystem/apply.sh
    python3 bindings/ports/replay/replay.py check-port bindings/ports/npm/js-modelcontextprotocol-server-filesystem

`apply.sh` copies the upstream `dist/` from `bindings/ports/upstream/npm/modelcontextprotocol__server-filesystem`,
applies `port.patch`, and links `node_modules/` to the upstream install's packages plus `@tower-mcp/server` to
`bindings/node`. Both sides run over stdio with the run's copy of `fixture/` as the one allowed directory.

## Checked

- Replay (`cases.json`): every list method; all 18 tools with hand-written valid calls on the fixture tree
  (head / tail, media, several files, write, append, dry-run and applied edits, nested directories, listings,
  tree with exclusions, move, copy, both deletes, search, file info) plus the generated valid and invalid calls;
  the template `file://{+path}` read for a text file, an image, a directory, a missing file and a path outside
  the allowed directory; unknown tool / resource / prompt.
- `delete_file` and `delete_directory` ask the client first: the server's `elicitation/create` request (message,
  schema, `_meta.progressToken`) is part of what is compared, and the file is gone only after the answer.
- The `roots/list` request the server sends after the handshake is compared too (it is sent without `params`).
- Outside the harness, original and port side by side on the same messages, equal streams apart from the
  capability noted below: a client without elicitation (refused, nothing deleted); the user declining,
  cancelling, and accepting without confirming; `--allow-unconfirmed-delete`; `--read-only` (tool list and a
  refused write); a client whose roots replace the command line's directories.
- The port loads no module of `@modelcontextprotocol/server`, `/core`, `/node` or `/sdk` at run time (checked
  with a `node --import` preload that records every module loaded: 146 modules, none of the SDK).

Three answers differ between two runs of the original and are compared by shape only (the harness marks them
itself): `get_file_info` twice (times) and one `move_file` error (a random temporary name).

## What the binding needed

- Multi-round-trip tools of SDK 2.x (`bindings/node/sdk-mrtr.js`, hooked into `sdk.js`): `inputRequired` with its
  builders, `inputResponse`, `acceptedContent`, `createRequestStateCodec`, `CLIENT_CAPABILITIES_META_KEY`, and the
  SDK's shim for a 2025 client: the embedded request is sent to the client by the server, the handler is called
  again with the answer and the verified `requestState` (`McpServer` option `requestState.verify`).
- `listRoots()` sends no `params`, as the SDK does.
- `localhostOriginValidation` exists as a name (see below).

## Differences that remain

- `initialize` answers `capabilities.resources.subscribe: false`, where the original leaves the member out.
  The harness treats the two as equal; a client reads both the same way.
- `notifications/roots/list_changed` from the client: the original asks `roots/list` again; the port does not
  (the engine consumes client notifications; a limit of the binding's SDK surface, see its README). The roots
  the client gave at the start stay in force.

## Not ported

- `--transport streamable-http` (`server/http.js`): carried with its imports changed, but it builds its own
  `node:http` listener around the SDK's `createMcpHandler` / `toNodeHandler` / `localhostOriginValidation`,
  which the binding has only as names that explain this when called (the engine listens itself). Not replayed.
- The factory always gets `era: "legacy"`. The 2026-07-28 revision, where the client itself answers the
  input-required result, was not checked.

## rules.json

Empty.
