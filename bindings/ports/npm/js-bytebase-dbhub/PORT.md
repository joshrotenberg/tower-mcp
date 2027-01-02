# @bytebase/dbhub 2.9.0 on @tower-mcp/server

Origin: npm `@bytebase/dbhub` 2.9.0 (https://github.com/bytebase/dbhub), MIT (`LICENSE` copied here).
Framework of the original: TypeScript SDK 2.x (`@modelcontextprotocol/server` 2.6.0, `McpServer`,
`serveStdio`; `createMcpHandler` + `@modelcontextprotocol/node` for its HTTP mode).

Ported file: the published compiled bundle `dist/index.js` (tsup output, about 4,200 lines; the other
files of `dist/` are the database connectors and are unchanged), not the TypeScript source. The package
is about 34,000 lines, so the port is `port.patch` against the installed 2.9.0 `dist/`.

Lines changed: +5 -5 (total 10; original 34256 lines, port 34256 lines)

- the five import lines: `@modelcontextprotocol/server` -> `@tower-mcp/server/v2` (three times),
  `@modelcontextprotocol/server/stdio` -> `@tower-mcp/server/v2/stdio`,
  `@modelcontextprotocol/node` -> `@tower-mcp/server/v2/node`.

Scope: the stdio transport (`--transport stdio`), which is what the manifest entry runs. DBHub's HTTP
mode (`--transport http`: an Express app that serves the workbench UI, its REST API and `/mcp` through
`createMcpHandler` / `toNodeHandler`) is NOT ported: the engine listens itself, and the binding's
`createMcpHandler` / `toNodeHandler` exist so that the bundle loads and throw with that explanation
when called.

Run: `./apply.sh` (copies the installed package's `dist/` and `package.json` to the git-ignored
`bindings/ports/upstream/_work/js-bytebase-dbhub-port/`, applies `port.patch`, links the upstream
install's packages and `bindings/node` as its `node_modules/`), then
`python3 bindings/ports/replay/replay.py check-port bindings/ports/npm/js-bytebase-dbhub`.
Both servers are started with `--dsn sqlite:///${FIXTURE}/shop.db`; `fixture/shop.db` (two tables, an
index, a view; written by `make_fixture.py`) is copied fresh for every run, so the write statements
of the cases do not carry over.

The SDK is not loaded by the port: a module hook that records every ESM resolution and CommonJS load
found 0 files of `@modelcontextprotocol/*` in the port process. zod and the SQLite driver come from the
upstream install.

Binding change made for this port: the `/v2` modules export `createMcpHandler`, `toNodeHandler` (both
throw when called, see above) and `CLIENT_INFO_META_KEY` (`bindings/node/sdk.js`, `sdk-v2.mjs`;
asserted in `test/sdk.test.mjs`).

Cases (both tools have valid calls; 34 requests, all byte-for-byte):
- `execute_sql`: selects, a join with aggregates, a view, two statements in one call with an insert,
  an update, an unknown table, mixed value types;
- `search_objects`: tables / views / columns / indexes at the three detail levels, with pattern, schema
  and table filters, a limit that truncates, a type SQLite does not have, an unknown schema.
Not verified: other database engines (PostgreSQL, MySQL, ... need their servers), `--demo`, the TOML
multi-source configuration with per-principal tool grants, config reload (`tool.remove()` and
re-registration while serving), and the HTTP mode as said above.

`rules.json` is empty.
