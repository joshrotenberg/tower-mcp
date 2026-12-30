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
this directory first on `PYTHONPATH`. `original.json` and `port.json` both start through `start.sh`, which
preloads `frozen_clock.c` (compiled with `cc` into the run's temp directory): the wall clock reads
2026-01-03T00:00:00Z in the original and in the port alike. Neither file is part of the port or of the line
count (`source` is `mcp_server_time/`), and no server code is changed for it. The SDK is not imported: `sys.modules` of the serving port holds no
`mcp`, `mcp_types` or `fastmcp` module.

## Cases

All three tools with valid calls. `convert_time` is recorded with explicit dates (offsets, fractional
offsets, the DST fold and gap, bad time, date and zone). `get_current_time`, `get_time_ago` and
`convert_time` without a date read the clock, which is frozen (above): they answer for
2026-01-03T00:00:00Z, the two recordings of the original are identical (no request is marked unstable),
and every one of those answers is compared in full. The recording holds no date of the day it was made,
so it does not go stale with the time of day or the date. No rules.

What the frozen clock costs: the clock does not advance inside a run, so nothing shows that two calls
read the clock separately; and the day the server calls "today" is always that Saturday.

## Not verified

`--transport streamable-http` was started once: `initialize` answered, a request with a foreign `Origin`
got 403 and one from a localhost origin 200. It is not part of the replay. In that mode the original binds
any `HOST` and still accepts only localhost origins; the port relies on the engine's Host and Origin checks,
which were tried on 127.0.0.1 only.
