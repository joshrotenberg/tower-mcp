# @modelcontextprotocol/server-postgres 0.6.2 on @tower-mcp/server

Origin: npm `@modelcontextprotocol/server-postgres` 0.6.2 (archived; source was
`modelcontextprotocol/servers` `src/postgres`). Licence MIT per its `package.json`; the tarball ships
no licence file, so there is none to copy. Framework of the original: `@modelcontextprotocol/sdk` 1.0.1,
low-level `Server` with `setRequestHandler`.

Ported file: the published compiled entry `dist/index.js` (the tarball has no TypeScript), as `index.js`.

Lines changed: +4 -3 (total 7; original 113 lines, port 114 lines)

- the three imports: `@modelcontextprotocol/sdk/...` -> `@tower-mcp/server/sdk/...`;
- one line added to the `Server` options: `supportedProtocolVersions: ["2024-11-05", "2024-10-07"]`,
  the list SDK 1.0.1 has built in, so `initialize` is answered with `2024-11-05` as the original
  answers it. The engine does not speak 2024-11-05: the binding rewrites the version in the
  `initialize` answer only (see `bindings/ENGINE_PROPOSALS.md`, "Protocol 2024-11-05").

Run: `./setup.sh` once (links the upstream install's packages and `bindings/node` into a git-ignored
`node_modules/`; `package.json` here only says the file is an ES module), start PostgreSQL with
`bindings/ports/manifest/tools/pg_fixture.sh start`, then
`python3 bindings/ports/replay/replay.py check-port bindings/ports/npm/js-modelcontextprotocol-server-postgres`.

The SDK is not loaded by the port: a module hook that records every ESM resolution and CommonJS load
found 0 files of `@modelcontextprotocol/*` in the port process (3 in the original's) while it answered
`initialize` and `tools/list`. `pg` comes from the upstream install.

Cases: `query` (the only tool) with 8 hand-written calls: three selects, an unknown table, a syntax
error, an insert (refused by the read-only transaction), a count that shows it left nothing, and two
statements in one call. For those `pg` returns an array of results, so the server's `result.rows` is
undefined and its text block goes out without `text`: SDK 1.0.1 does not check what a handler returns,
and the port answers with the same `{"content":[{"type":"text"}],"isError":false}`. The
auto-generated calls and the invalid calls are sent too. The one resource (`postgres://.../t/schema`)
is read; `resources/templates/list` and `prompts/list` are not supported by the original (-32601).

`rules.json` is empty.
