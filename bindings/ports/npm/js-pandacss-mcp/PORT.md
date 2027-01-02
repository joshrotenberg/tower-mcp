# js-pandacss-mcp

Port of `@pandacss/mcp` 2.8.0 (https://github.com/chakra-ui/panda, `packages/mcp`, tag `@pandacss/mcp@2.8.0`,
MIT, `LICENSE.md` kept) from `@modelcontextprotocol/sdk` 1.32.3 `McpServer` to `@tower-mcp/server/sdk`.

The package is published as a tsup bundle and its bin (`bin.js`) loads `dist/cli.js` (CommonJS). The port is
that compiled entry with its two `require("@modelcontextprotocol/sdk/server/...")` lines changed; the
TypeScript source (`src/server.ts`, a pnpm workspace package) was not rebuilt. `bin.js` is an unchanged copy.

Lines changed: +2 -2 (total 4; original 312 lines, port 312 lines)

## Running

`./setup.sh` once (links the upstream install's packages, without `@modelcontextprotocol`, and the binding
into `./node_modules`; the SDK is not resolvable from the port: `MODULE_NOT_FOUND`).

`python3 bindings/ports/replay/replay.py check-port bindings/ports/npm/js-pandacss-mcp`

## Cases

12 tools, all with valid calls. `fixture/` is a Panda project whose config defines a token, a semantic
token, a recipe, a pattern, keyframes and text / layer / animation styles, and one source file that uses
them, so every tool has something to report. Hand-written cases give `get_tokens`, `get_semantic_tokens`,
`get_recipes`, `get_patterns` an existing and an unknown name (the latter is the server's own `isError`
answer) and `get_usage_report` two scopes. No network, no credentials.

## What the binding needed

The server registers `process.stdin.on("end" | "close")` handlers before connecting. Touching
`process.stdin` makes Node switch fd 0 to non-blocking, and the engine's stdio reader then took `EAGAIN`
for the end of input and exited before the handshake. Fixed in `bindings/core/src/stdio_gate.rs` (the pump
waits for readability on `WouldBlock`); that fix was made by another agent while this port was being
debugged, and this port passes with it.

## Rules

`rules.json` is empty.
