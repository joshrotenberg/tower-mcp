# js-tlaplus-mcp

Port of `tlaplus-mcp` 1.0.3 (https://github.com/sonoisa/tlaplus-mcp, tag `v1.0.3`, MIT, `LICENSE` kept) from
`@modelcontextprotocol/sdk` 1.32.3 `McpServer` to `@tower-mcp/server/sdk`.

The package is published as `tsc` output; the port is its `build/` directory with the SDK imports changed in
`index.js` (`StdioServerTransport`), `server.js` (`McpServer`) and, for the types only, `server.d.ts`. The
TypeScript source was not rebuilt. `package.json` is an unchanged copy (`build/package-info.js` reads the
name and version from it).

Lines changed: +3 -3 (total 6; original 938 lines, port 938 lines)

## Running

Needs Java (the tools run `java -cp lib/tla2tools.jar ...`). `./setup.sh` once: links the upstream install's
packages (without `@modelcontextprotocol`; the SDK is not resolvable from the port: `MODULE_NOT_FOUND`) and
the binding into `./node_modules`, and links `./lib` to the upstream package's `lib/` (the 4 MB
`tla2tools.jar` is not copied into the repository; `lib` is git-ignored here).

`python3 bindings/ports/replay/replay.py check-port bindings/ports/npm/js-tlaplus-mcp`

## Cases

3 tools, 3 resources, 2 prompts, all covered with valid calls: `sany_parse` (a valid module, a syntax error),
`pluscal_translate` (an algorithm, a module without one), `tlc_check` (passes; invariant violated with
`dumpTrace`; deadlock; deadlock check off with two workers). No network, no credentials.

Seven answers are unstable in the original itself (temporary directory names, TLC's seed, start and finish
times); the harness excuses exactly the places where its two recordings of the original differ.

Not verified exactly: `rawOutput` quotes the path of `tla2tools.jar`, which is
`.../upstream/npm/tlaplus-mcp/node_modules/tlaplus-mcp/lib/` for the original and `./lib/` (the link) for
the port. That path sits inside a stretch of `rawOutput` the harness already treats as unstable, so the
difference is not flagged. The structured fields (`valid`, `errors`, `success`, `states`, `violation`,
`trace`) are compared exactly.

## Rules

`rules.json` is empty.
