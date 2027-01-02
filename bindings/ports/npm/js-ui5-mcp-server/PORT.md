# js-ui5-mcp-server

Port of `@ui5/mcp-server` 0.3.3 (https://github.com/UI5/mcp-server, Apache-2.0, `LICENSE` kept) from
`@modelcontextprotocol/sdk` 1.32.3 `McpServer` to `@tower-mcp/server/sdk`.

The package is published as `tsc` output (`lib/`, 4,677 lines), so the port is kept as `port.patch` against
the published package: the two SDK imports of `lib/server.js` (`McpServer`, `StdioServerTransport`), plus the
SDK type imports of three `.d.ts` files. The TypeScript source was not rebuilt.

Lines changed: +6 -6 (total 12; original 4677 lines, port 4677 lines)

## Running

`./apply.sh` writes the runnable port to `bindings/ports/upstream/_work/js-ui5-mcp-server-port/` (git-ignored):
`lib/`, `bin/` and `package.json` copied and patched, the rest of the package (`resources/`: templates and
guidelines) linked, and a `node_modules` that links the upstream install's packages (without
`@modelcontextprotocol`; the SDK is not resolvable from the port: `MODULE_NOT_FOUND`) and the binding.

`python3 bindings/ports/replay/replay.py check-port bindings/ports/npm/js-ui5-mcp-server`

Both entries set `UV_THREADPOOL_SIZE=1`. `create_integration_card` lists the generated files in the order
`globby` finishes reading the template directories, which is a race in the server itself: 3 of 30 calls
of the ORIGINAL gave another order with the default thread pool, 0 of 30 with one thread (same for the
port). The setting is the same for both servers and does not touch the engine's own threads.

## Cases

10 tools, all with valid calls. `fixture/app` is a small OpenUI5 1.120.52 project (with deprecated API use for
the linter), `fixture/bad-manifest.json` a manifest with schema violations. `UI5_DATA_DIR` points into the
run's temp directory, so nothing is cached between runs.

Network: `get_version_info` and `get_api_reference` fetch from `sdk.openui5.org`, `run_manifest_validation`
fetches the manifest schema from `raw.githubusercontent.com`, `get_typescript_conversion_guidelines` asks
`registry.npmjs.org` for latest versions. They were reachable here and answered identically in both
recordings of the original and in the port; a recording made on another day may differ in those four tools.
`create_ui5_app` is run with `runNpmInstall: false` and `initializeGitRepository: false` and a fixed
framework version; its OData options are not exercised. No credentials.

## Rules

`rules.json` is empty.
