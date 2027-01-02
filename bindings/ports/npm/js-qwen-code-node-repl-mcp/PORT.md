# js-qwen-code-node-repl-mcp

Port of `@qwen-code/node-repl-mcp` 0.33.3 (npm tarball; Apache-2.0, `LICENSE` kept) from
`@modelcontextprotocol/sdk` `McpServer` + `StdioServerTransport` to `@tower-mcp/server/sdk`.

The package ships compiled JavaScript (`dist/`, 7,043 lines), so the port is a patch, not a copy:
`port.patch` changes the two SDK imports (`dist/mcp-server.js`: `McpServer`; `dist/index.js`:
`StdioServerTransport`). Nothing else differs.

Lines changed: +2 -2 (total 4; original 7043 lines, port 7043 lines)

## Running

`./apply.sh` writes the runnable port to the git-ignored `bindings/ports/upstream/_work/js-qwen-code-node-repl-mcp-port/`:
a `node_modules` tree that links every package of the upstream install
(`bindings/ports/upstream/npm/qwen-code__node-repl-mcp`), except the server package (a copy with `port.patch`
applied) and `@tower-mcp/server` (a copy of what `bindings/node` publishes plus this machine's addon). The
entry's `prepare` step brings that copy up to date before every start, so a rebuild needs no rerun. `@modelcontextprotocol/*` is left out of the tree, so the SDK cannot be
resolved from the port; the patched files import nothing else from it (`grep -r modelcontextprotocol dist`
in the port finds nothing).

`python3 bindings/ports/replay/replay.py check-port bindings/ports/npm/js-qwen-code-node-repl-mcp`

## Cases

Two tools, `js` and `js_reset`, both with valid and invalid calls. The opening sequence shows that state
survives between `js` calls and that `js_reset` clears it. `js` cases: output through `nodeRepl.write`, a
thrown `Error` (with a fixed `stack`, the real one names the install path), a syntax error, a thrown string,
200,000 characters of output, a bare expression. No network, no credentials. `HOME` is a temporary directory.

## Rules

`rules.json` is empty.
