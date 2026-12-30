# @modelcontextprotocol/server-sequential-thinking on @tower-mcp/server

Origin: npm `@modelcontextprotocol/server-sequential-thinking` 2.2.2 (repository
https://github.com/modelcontextprotocol/servers, `src/sequentialthinking`), built on
`@modelcontextprotocol/server` 2.6.0. Licence: see `LICENSE` (the upstream file, unchanged).

What is ported: the compiled entry. The package publishes only `dist/*.js` (plain, unbundled ES modules) and
upstream has no per-package tag, so no TypeScript source was staged. `server/` holds the four files of `dist/`;
`package.json` is the upstream file, unchanged (it gives `"type": "module"` and the version that
`version.js` reads).

Lines changed: +4 -4 (total 8; original 592 lines, port 592 lines)

| File | Change |
|---|---|
| `server/index.js` | `@modelcontextprotocol/server/stdio` -> `@tower-mcp/server/v2/stdio`, `@modelcontextprotocol/server` -> `@tower-mcp/server/v2` |
| `server/http.js` | `@modelcontextprotocol/server` -> `@tower-mcp/server/v2`, `@modelcontextprotocol/node` -> `@tower-mcp/server/v2/node` |
| `server/lib.js`, `server/version.js` | none |

## Running

`./setup.sh` makes `node_modules/` (git-ignored): links to the packages of the upstream install under
`bindings/ports/upstream/npm/modelcontextprotocol__server-sequential-thinking/node_modules` (zod, chalk) and
`@tower-mcp/server` linked to `bindings/node`. Nothing is copied. Then

    python3 bindings/ports/replay/replay.py check-port bindings/ports/npm/js-modelcontextprotocol-server-sequential-thinking

Both sides run with `DISABLE_THOUGHT_LOGGING=true` (the manifest's entry), over stdio.

## Checked

- Replay: every list method, the one tool with 9 valid calls (7 hand-written in `cases.json`: plain, string
  coercion, revision, branch, last thought, and two that the server itself rejects with its own text; 2
  generated) and the generated invalid calls, unknown tool / resource / prompt.
- The port loads no module of `@modelcontextprotocol/server`, `/core`, `/node` or `/sdk` at run time: checked
  with a `node --import` preload that records every module loaded (115 modules, 0 from those packages; the
  original loads them). `@modelcontextprotocol/*` stays in `node_modules` only because it is the upstream install.

## Not ported

- `--transport streamable-http` (`server/http.js`). The file is carried with its imports changed, but it builds
  its own `node:http` listener around the SDK's `createMcpHandler` / `toNodeHandler`, which the binding does not
  have: the engine listens itself. Starting the port with that flag fails at import. Not replayed.

## rules.json

Empty.
