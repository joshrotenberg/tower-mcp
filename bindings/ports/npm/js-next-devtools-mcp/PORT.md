# next-devtools-mcp 0.4.2 on @tower-mcp/server

Origin: npm `next-devtools-mcp` 0.4.2 (https://github.com/vercel/next-devtools-mcp, tag v0.4.2), MIT
(`LICENSE` copied here). Framework of the original: `@modelcontextprotocol/sdk` 1.25.2, low-level
`Server` with `setRequestHandler`, plus the SDK's `toJsonSchemaCompat` for the listed schemas.

Ported files: the published compiled JavaScript (`dist/`), not the TypeScript source. The two files
that change are kept here in full under `changed/` (paths relative to `dist/`; a directory named
`dist` is git-ignored in this repository): `index.js` and `_internal/tool-input-schema.js`.

Lines changed: +4 -4 (total 8; original 1464 lines, port 1464 lines)

- `index.js`: the three SDK imports -> `@tower-mcp/server/sdk/...`;
- `_internal/tool-input-schema.js`: `@modelcontextprotocol/sdk/server/zod-json-schema-compat.js` ->
  `@tower-mcp/server/sdk/server/zod-json-schema-compat.js`.

Run: `./apply.sh` (copies the installed package's `dist/` and `package.json` to the git-ignored
`bindings/ports/upstream/_work/js-next-devtools-mcp-port/`, puts `changed/` over it, links the
upstream install's packages and `bindings/node` as its `node_modules/`), then
`python3 bindings/ports/replay/replay.py check-port bindings/ports/npm/js-next-devtools-mcp`.
Both servers run with the staged Next 16.5.3 project (`upstream/npm/next-devtools-mcp/fixture-nextproj`)
as working directory and `NEXT_TELEMETRY_DISABLED=1`.

The SDK is not loaded by the port: a module hook that records every ESM resolution and CommonJS load
found 0 files of `@modelcontextprotocol/*` in the port process. `zod`, `undici`, `find-process` and
`pid-port` come from the upstream install.

Binding change made for this port: `toJsonSchemaCompat` is exported from the `/sdk` modules
(`bindings/node/zod.js`, `sdk.js`, `sdk-v1.mjs`, `sdk.d.ts`; unit test in `test/sdk.test.mjs`).

Cases (all 4 tools have valid calls):
- `browser_eval`: with and without `task` (agent-browser is not installed, so the "install" answer);
- `nextjs_docs`: the staged project (bundled docs found), a project that only declares `next ^15`,
  a project without Next;
- `nextjs_index`: discovery with no dev server running, and a direct probe of port 8859 (nothing
  listens) as number and as string;
- `nextjs_call`: port 8859 (connection refused, the tool's own error text), and `args` as a string
  (rejected by the server's own zod check, a JSON-RPC -32603 in both).
Not verified: answers with a running `next dev` (none is staged), so `nextjs_index` / `nextjs_call`
are covered by their "no server" and "cannot connect" answers only.

`rules.json` is empty.
