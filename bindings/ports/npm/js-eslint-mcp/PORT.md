# js-eslint-mcp

Port of `@eslint/mcp` 0.3.17 (https://github.com/eslint/rewrite, `packages/mcp`, tag `mcp-v0.3.17`, Apache-2.0,
`LICENSE` kept) from `@modelcontextprotocol/sdk` 1.32.3 `McpServer` to `@tower-mcp/server/sdk`.

The package is published as plain JavaScript; `src/` is a copy of its two files with the two SDK imports
changed (`mcp-server.js`: `McpServer`; `mcp-cli.js`: `StdioServerTransport`). Nothing else differs.

Lines changed: +2 -2 (total 4; original 95 lines, port 95 lines)

## Running

`./setup.sh` once: it links the packages of the upstream install (`bindings/ports/upstream/npm/eslint__mcp`,
git-ignored) and the binding (`bindings/node`) into `./node_modules`. `@modelcontextprotocol` is left out of
the links, so the original's framework cannot be resolved from the port (checked with
`createRequire(...).resolve('@modelcontextprotocol/sdk/server/mcp.js')`: `MODULE_NOT_FOUND`).

`python3 bindings/ports/replay/replay.py check-port bindings/ports/npm/js-eslint-mcp`

## Cases

One tool, `lint-files`. `fixture/` is an ESLint project (`eslint.config.mjs` with `no-var`, a file with a
finding, a clean file). Valid calls: one file, a clean file, two files, a missing file (ESLint throws; the
answer is the SDK's `isError` result) and an empty list (refused by the zod schema). No network, no credentials.

## Rules

`rules.json` is empty.
