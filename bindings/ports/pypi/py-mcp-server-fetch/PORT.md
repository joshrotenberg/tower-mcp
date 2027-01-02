# mcp-server-fetch on tower-mcp

Origin: PyPI `mcp-server-fetch` 2026.12.25 (https://github.com/modelcontextprotocol/servers, `src/fetch`), MIT
(`LICENSE`, copied from the wheel). Framework of the original: the official SDK's `MCPServer` (mcp 2.4.1).

The package is 3,568 lines in 12 files, so the port is `port.patch` against the installed package.
`./apply.sh` writes the runnable port to `bindings/ports/upstream/_work/py-mcp-server-fetch-port/`
(git-ignored), which is what `port.json` runs. Run it once after checkout.

Lines changed: +10 -26 (total 36; original 3153 lines, port 3137 lines)

## What changed

- `server.py`: five import lines (`tower_mcp.mcpserver`, `.exceptions`, `.context`, `tower_mcp.types`). The
  `reject_unknown_names` middleware (`server.middleware.append(...)`), the tool and the prompt are as upstream.
- `allowlist.py`: the `ToolError` import.
- `transport.py`: `server.run_http_async(host=..., port=...)` instead of the SDK's ASGI app under uvicorn; the
  engine makes the localhost Origin check, so `LocalhostOriginMiddleware` and its imports are gone.

## How it runs

Both entries start behind `fixture/with_site.py`, which serves `fixture/site` on 127.0.0.1:8710, and pass
`--allow-private-ips` so that the server may fetch from it. Node.js is on `PATH`, so both sides extract with
Readability.js. `port.json` runs `python -m mcp_server_fetch` with the upstream venv's interpreter and the
work directory first on `PYTHONPATH`. The SDK is not imported: `sys.modules` of the serving port holds no
`mcp`, `mcp_types` or `fastmcp` module.

## Cases

The one tool, `fetch`: an HTML page simplified, raw, a long page in two slices and past its end, JSON, plain
text; errors: 404, a page `robots.txt` disallows, a closed port, a malformed URL, and arguments the strict
schema refuses. The `fetch` prompt: a page, a page robots would disallow (allowed for a manual fetch), a 404
(returned as the prompt text), a malformed URL and a missing one (`-32602` from the tool and from the
middleware). Nothing differs between the two recordings of the original. No rules.

Only the local site is fetched. Public hosts, `https:`, redirects, `--proxy-url` and `--allowed-hosts` are
not covered.

## Not verified

`--transport streamable-http` was started once and answered `initialize`; it is not part of the replay.
