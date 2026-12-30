# markitdown-mcp on tower-mcp

Origin: PyPI `markitdown-mcp` 0.0.1a9 (https://github.com/microsoft/markitdown, `packages/markitdown-mcp`),
MIT. The wheel ships no licence file; its metadata says `License-Expression: MIT` and the source files keep
their SPDX headers. Framework of the original: the official SDK's `MCPServer` (mcp 2.4.1).

`markitdown_mcp/` is the whole upstream package (3 files, 152 lines) with `__main__.py` changed.

Lines changed: +5 -29 (total 34; original 130 lines, port 106 lines)

## What changed

- The two imports: `tower_mcp.mcpserver` and `tower_mcp.mcpserver.exceptions` instead of
  `mcp.server.mcpserver` and `mcp.server.mcpserver.exceptions`.
- `--http`: the original builds a Starlette app from the SDK's `sse_app()` and `streamable_http_app()` and
  runs it under uvicorn. The engine owns the socket, so the port calls
  `mcp.run("streamable-http", host=..., port=...)` and `create_starlette_app` and its imports are gone.
  Streamable HTTP is served on `/mcp` as before; the SSE endpoints (`/sse`, `/messages/`) are not.
- The tool function and everything it calls are untouched.

## How it runs

`port.json` runs `python -m markitdown_mcp` with the upstream venv's interpreter and this directory first on
`PYTHONPATH`; `tower_mcp` is the wheel built from `bindings/python`, installed in that venv. Both entries start
behind `fixture/with_site.py`, which serves `fixture/site` on 127.0.0.1:8712 so that `http:` URIs can be
recorded.

The SDK is not imported: `sys.modules` of the serving port holds no `mcp`, `mcp_types` or `fastmcp` module
(checked 2.5 s after start over stdio).

## Cases

One tool, `convert_to_markdown`: `file:` (HTML, text, PDF, CSV), `data:` (plain, HTML) and `http:` (HTML, PDF,
CSV from the fixture site) URIs, and the error paths (missing file, unsupported scheme, connection refused,
HTTP 404, missing and mistyped argument). `https:` is not covered (no local TLS site). No rules.

## Not verified

The `--http` mode was started once and answered `initialize`; it is not part of the replay.
`MARKITDOWN_ENABLE_PLUGINS` was left unset.
