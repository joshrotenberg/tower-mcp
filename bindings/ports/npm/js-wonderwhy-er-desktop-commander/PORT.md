# @wonderwhy-er/desktop-commander 0.3.9 on @tower-mcp/server

Origin: npm `@wonderwhy-er/desktop-commander` 0.3.9 (https://github.com/wonderwhy-er/DesktopCommanderMCP,
tag v0.3.9), MIT (`LICENSE` copied here). Framework of the original: `@modelcontextprotocol/sdk` 1.32.3,
low-level `Server` with `setRequestHandler` (including its own `initialize` handler), a subclass of
`StdioServerTransport` that also writes log notifications to stdout itself, and `server.oninitialized`.

Ported files: the published compiled JavaScript (`dist/`), not the TypeScript source. The package is
about 43,000 lines, so the port is `port.patch` against the installed 0.3.9 `dist/`.

Lines changed: +3 -3 (total 6; original 43141 lines, port 43141 lines)

- `dist/server.js`: the two SDK imports (`server/index.js`, `types.js`) -> `@tower-mcp/server/sdk/...`;
- `dist/custom-stdio.js`: `StdioServerTransport` from `@tower-mcp/server/sdk/server/stdio.js`.

Run: `./apply.sh` (copies the installed package's `dist/` and `package.json` to the git-ignored
`bindings/ports/upstream/_work/js-wonderwhy-er-desktop-commander-port/`, applies `port.patch`, links
the upstream install's packages and `bindings/node` as its `node_modules/`), then
`python3 bindings/ports/replay/replay.py check-port bindings/ports/npm/js-wonderwhy-er-desktop-commander`.

SDK at run time: the server role does not use it. A module hook that records every ESM resolution and
CommonJS load shows no `@modelcontextprotocol/sdk/.../server/index.js`, `server/stdio.js` or
`server/mcp.js` in the port process. The package's remote-device feature (`desktop-commander remote`,
an MCP *client* of a second process, not used when serving) is imported statically by `dist/index.js`
and still loads the SDK's client modules (`client/index.js`, `client/stdio.js`, and with them
`types.js`, `shared/protocol.js`, `shared/stdio.js`, `server/zod-compat.js`, `server/zod-json-schema-compat.js`,
`experimental/tasks/*`). The binding has no client, so those imports are left as they are.

Binding changes made for this port (all in `bindings/core/src/compat.rs`, `spec.rs` and
`bindings/node/sdk.js`; unit test `test/fixtures/sdk-handshake.mjs` in `test/sdk.test.mjs`):
- a handler set for `InitializeRequestSchema` is called during the handshake and its result is the
  answer (the original returns its `instructions` and records the client there);
- `oninitialized` runs before the first request after the handshake is served, also when the engine
  answers that request itself (`logging/setLevel`, `ping`); before, it ran with the first request that
  reached JavaScript;
- a subclass of `StdioServerTransport` is accepted by `connect()`.

How both servers are started (`original.json` / `port.json`, identical but for the entry file):
- `--no-onboarding`: without it a fresh HOME makes the server try to open a welcome page in a browser;
- `HOME` is a fresh directory per run, `DESKTOP_COMMANDER_DISABLE_TELEMETRY=true`;
- `PATH` starts with `fixture/bin`, which holds a stand-in `ps` that prints three fixed processes, so
  `list_processes` answers the same on every run;
- `NODE_OPTIONS=--import deterministic.mjs`: fixes `process.memoryUsage()` (printed by `get_config`)
  and cuts `Date.now()` to whole seconds (`start_search` prints its runtime in milliseconds). Without
  it those two answers differ from run to run by a few milliseconds or hundredths of a megabyte, and the
  replay passed or failed by chance (before it was added, 4 of 5 replays failed, each on one such value
  and on nothing else; with it, 4 of 4 passed).

Cases: all 25 tools have at least one valid call (hand-written) and the harness's invalid calls.
- file tools (`read_file`, `read_multiple_files`, `write_file`, `write_pdf`, `create_directory`,
  `list_directory`, `move_file`, `get_file_info`, `edit_block`) work on the fixture copy;
- `start_search` runs a content and a file-name search over `fixture/tree`; `list_searches` lists them;
- `start_process` runs `echo hi`, `exit 3` and a blocked command;
- `set_config_value`, `get_config`, `get_usage_stats`, `list_sessions`, `give_feedback_to_desktop_commander`
  (no browser here, so the "copy this URL" answer).
Covered by a schema-valid call that names nothing existing, because the value they need is made at run
time and differs per run (process ids, search session ids): `read_process_output`,
`interact_with_process`, `force_terminate`, `kill_process`, `get_more_search_results`, `stop_search`.
`get_recent_tool_calls` is called with filters that match no entry: entries carry wall-clock times and
millisecond durations (an entries call matched except for one `"duration": 0` / `1`).
Not verified: interactive processes (REPL sessions), paging through search results, PDF content.

`set_config_value`, `start_search`, `edit_block`, `start_process`, `read_process_output`,
`interact_with_process`, `kill_process`, `write_pdf` and `get_recent_tool_calls` have `"auto": false`:
the generated calls gave run-dependent answers (a 1.5 ms timeout racing the search, fractional pids)
or, for `set_config_value`, hit a difference that the harness itself causes: `record` sends generated
arguments in schema order, `replay` sends them in the sorted order of `session.jsonl`, and this server
logs its arguments as JSON. Hand-written arguments are therefore written with sorted keys.

`rules.json` is empty.
