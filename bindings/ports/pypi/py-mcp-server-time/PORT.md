# mcp-server-time on tower-mcp

Origin: PyPI `mcp-server-time` 2026.12.25 (https://github.com/modelcontextprotocol/servers, `src/time`), MIT.
The wheel ships no licence file; its metadata says `License: MIT`. Framework of the original: the official
SDK's `MCPServer` (mcp 2.4.1).

`mcp_server_time/` is the whole upstream package (4 files, 692 lines) with `server.py` and `transport.py`
changed.

Lines changed: +9 -25 (total 34; original 579 lines, port 563 lines)

## What changed

- `server.py`: five import lines. `MCPServer`, `ToolError`, `MCPError`, `INVALID_PARAMS`, `ToolAnnotations`
  and the middleware annotation names come from `tower_mcp.mcpserver`, `tower_mcp.mcpserver.exceptions`,
  `tower_mcp.mcpserver.context` and `tower_mcp.types`. Nothing else: the `reject_unknown_tools` middleware,
  `subscriptions=False` and the three tools are as upstream.
- `transport.py`: the original wraps the SDK's `streamable_http_app()` in its own ASGI Origin check and runs
  uvicorn. The port calls `server.run_http_async(host=..., port=...)`; the engine serves `/mcp` and makes the
  localhost Origin check itself, so `LocalhostOriginMiddleware` and the uvicorn and starlette imports are gone.

## How it runs

`port.json` runs `python -m mcp_server_time --local-timezone UTC` with the upstream venv's interpreter and
this directory first on `PYTHONPATH`. The SDK is not imported: `sys.modules` of the serving port holds no
`mcp`, `mcp_types` or `fastmcp` module.

## Cases

All three tools with valid calls. `convert_time` is recorded with explicit dates (offsets, fractional
offsets, the DST fold and gap, bad time, date and zone), so those answers never change. `get_current_time`
and `get_time_ago` read the clock: the two recordings of the original differ there and the harness excuses
exactly the changing tokens (`unstable-in-original`, 8 requests). No rules.

The clock is not frozen, so `day_of_week` and the date that `convert_time` assumes when none is given are
those of the day of the recording (2026-12-30 UTC). Replaying on another day needs
`check-port --rerecord`. The `get_time_ago` case (3 days, 2 hours, 1 minute, 30 seconds back, in
Europe/Paris) also changes its `day_of_week` at 02:01:30 Paris time, so a recording made before that
moment stops matching after it on the same day (seen in the integration rerun: recorded 00:31 UTC,
replayed 01:53 UTC, original and port both answered Sunday for the recorded Saturday).

## Not verified

`--transport streamable-http` was started once: `initialize` answered, a request with a foreign `Origin`
got 403 and one from a localhost origin 200. It is not part of the replay. In that mode the original binds
any `HOST` and still accepts only localhost origins; the port relies on the engine's Host and Origin checks,
which were tried on 127.0.0.1 only.
