# @modelcontextprotocol/server-memory on @tower-mcp/server

Origin: npm `@modelcontextprotocol/server-memory` 2.2.4 (repository
https://github.com/modelcontextprotocol/servers, `src/memory`), built on `@modelcontextprotocol/server` 2.6.0.
Licence: see `LICENSE` (the upstream file, unchanged).

What is ported: the compiled entry. The package publishes only `dist/*.js` (plain, unbundled ES modules) and
upstream has no per-package tag, so no TypeScript source was staged. `server/` holds the three files of `dist/`;
`package.json` is the upstream file, unchanged (`"type": "module"`, and the version `version.js` reads).

Lines changed: +4 -4 (total 8; original 2122 lines, port 2122 lines)

| File | Change |
|---|---|
| `server/index.js` | `@modelcontextprotocol/server/stdio` -> `@tower-mcp/server/v2/stdio`, `@modelcontextprotocol/server` -> `@tower-mcp/server/v2` |
| `server/http.js` | `@modelcontextprotocol/server` -> `@tower-mcp/server/v2`, `@modelcontextprotocol/node` -> `@tower-mcp/server/v2/node` |
| `server/version.js` | none |

## Running

`./setup.sh` makes `node_modules/` (git-ignored): links to the packages of the upstream install under
`bindings/ports/upstream/npm/modelcontextprotocol__server-memory/node_modules` (zod) and `@tower-mcp/server`
linked to `bindings/node`. Nothing is copied. Then

    python3 bindings/ports/replay/replay.py check-port bindings/ports/npm/js-modelcontextprotocol-server-memory

Both sides run over stdio with `MEMORY_FILE_PATH=${FIXTURE}/memory.jsonl`, so every run starts from an absent
graph file in the run's own directory.

## Checked

- Replay: every list method; all 9 tools, each with hand-written valid calls on a graph that two `$sequence`
  calls build (`cases.json`: duplicates skipped, unknown entities, partial deletes, type filter, limits) plus the
  generated valid and invalid calls; the resource read, `resources/subscribe` and `resources/unsubscribe`;
  unknown tool / resource / prompt.
- Outside the harness (it subscribes only after the tool calls): subscribe, write, unsubscribe, write. The
  original and the port send the same 10 messages in the same order, `notifications/resources/updated` ahead
  of the answer of each write while subscribed and none after unsubscribing.
- The port loads no module of `@modelcontextprotocol/server`, `/core`, `/node` or `/sdk` at run time (checked
  with a `node --import` preload that records every module loaded).

## What the binding needed

- `serveStdio(factory, { onerror })` hands the factory `{ era }` and returns its handle at once (`sdk.js`).
- The server's own `resources/subscribe` / `resources/unsubscribe` handlers are called, and its
  `sendResourceUpdated` reaches the client for the URIs the server keeps (`sdk.js`, `bindings/core`: raw methods
  `resources/subscribe` / `resources/unsubscribe`, context operation `notify_raw`). Over stdio only; see
  `bindings/ENGINE_PROPOSALS.md`.

## Not ported

- `--transport streamable-http` (`server/http.js`): carried with its imports changed, but it builds its own
  `node:http` listener around the SDK's `createMcpHandler` / `toNodeHandler`, which the binding does not have
  (the engine listens itself). Starting the port with that flag fails at import. Not replayed.
- The factory always gets `era: "legacy"`. For a 2026-07-28 client the original announces every graph change
  on the client's `subscriptions/listen` stream without `resources/subscribe`; the port was not checked on that
  revision.

## rules.json

Empty.
