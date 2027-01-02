# excel-mcp-server on tower-mcp

Origin: PyPI `excel-mcp-server` 2.6.4 (https://github.com/haris-musa/excel-mcp-server), MIT (`LICENSE`, copied
from the wheel). Framework of the original: the official SDK's `MCPServer`, mcp 2.4.1.

The package is 34,601 lines, so the port is `port.patch` against the installed package. `./apply.sh` writes
the runnable port to `bindings/ports/upstream/_work/py-excel-mcp-server-port/` (git-ignored), which is what
`port.json` runs. Run it once after checkout.

Lines changed: +8 -7 (total 15; original 34601 lines, port 34602 lines)

## What changed

- Six import lines (one of them in two files) in `excel_mcp/server/__init__.py`, `http.py`, `registry.py` and `workbook_tools.py`:
  `mcp.server.mcpserver` → `tower_mcp.mcpserver`, `mcp.server.mcpserver.exceptions` →
  `tower_mcp.mcpserver.exceptions`, `mcp.types` → `tower_mcp.types`.
- `excel_mcp/server/http.py`, `serve()`: the original builds the SDK's Starlette app, wraps it in its
  `BearerTokenMiddleware` and runs uvicorn. The port hands the same settings to the engine:

  ```python
  auth = {"type": "bearer", "tokens": [token]} if token else None
  server.run("streamable-http", host=host, port=port, auth=auth)
  ```

  `build_app()` and `BearerTokenMiddleware` are left in the file as they were and are no longer called;
  `build_app()` would fail if something called it (`MCPServer` here has no `streamable_http_app`).

## How it runs

`port.json` runs `python -m excel_mcp stdio` with the upstream venv's interpreter and the work directory first
on `PYTHONPATH`. The SDK is not imported: after `tools/list` and a `create_workbook` call over stdio the
port's `sys.modules` holds no `mcp`, `mcp_types` or `fastmcp` module (checked at interpreter exit).

## Cases

`cases.json` builds a workbook in the fixture copy (`$sequence`: sheets, data, a table, a chart, a pivot
table, formatting, validation) and then calls every one of the 46 tools on it with hand-written arguments,
plus the synthesised invalid calls. `import_workbook` gets a workbook as base64 that an earlier
`export_workbook` of the original returned.

- 45 of 46 tools have a valid call that succeeds.
- `read_vba` is covered **by its error path only** (the fixture has no macro-enabled workbook; the tools
  that write VBA are not registered without `--allow-vba-write`).
- `list_workbooks` is called on a directory without workbooks (it answers `{}`) and on a missing one. A
  listing with workbooks in it cannot be compared: see below.

No rules.

## Not verified

- **Streamable HTTP is not replayed.** Tried by hand on port 8720 with `EXCEL_MCP_AUTH_TOKEN` set: no token
  and a wrong token get 401, the right token gets 200. The original's `/healthz`-style behaviour of its own
  Starlette app, if any, was not compared.
- `list_workbooks` with workbooks present. Its `structuredContent` is `{<absolute path>: <size>}`; the
  harness rewrites fixture paths in values and not in object **keys**, so the two recordings of the original
  already disagree and the port's keys can never match. Reported as a harness gap, not worked around with a
  rule.
- A successful `read_vba`.
