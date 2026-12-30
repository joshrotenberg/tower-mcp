# duckduckgo-mcp-server on tower-mcp

Origin: PyPI `duckduckgo-mcp-server` 0.8.0 (https://github.com/nickclyde/duckduckgo-mcp-server), MIT
(`LICENSE`, copied from the wheel). Framework of the original: the official SDK's `MCPServer` (mcp 2.4.1).

The package is 4,478 lines (the server and its tests), so the port is `port.patch` against the installed
package. `./apply.sh` writes the runnable port to
`bindings/ports/upstream/_work/py-duckduckgo-mcp-server-port/` (git-ignored), which is what `port.json` runs.
Run it once after checkout.

Lines changed: +17 -68 (total 85; original 3814 lines, port 3763 lines)

## What changed (all in `server.py`)

- The import: `from tower_mcp.mcpserver import MCPServer, Context`.
- One added line, `import pydantic`. The binding uses pydantic for argument validation only when the program
  has imported it; the original got it through the SDK. Without the line the tools work, but an invalid
  argument is reported in the binding's own shorter words.
- `_build_transport_security` returns the engine's options (`allowed_hosts`, `allowed_origins`,
  `disable_host_validation`, `disable_origin_validation`) instead of the SDK's `TransportSecuritySettings`.
- The HTTP branch of `main()`: the original mounts the SDK's SSE and streamable HTTP apps in Starlette with a
  CORS middleware and runs uvicorn. The port calls `mcp.run(transport="streamable-http", ...)` with those
  options. Not carried over: the SSE transport (`--transport sse` is a usage error), the CORS headers, and
  the `/health` route (`@mcp.custom_route` is accepted and not served).
- The three tools, the searcher, the fetcher and the `ctx.info` / `ctx.error` calls are as upstream.

## How it runs

Both entries start behind `fixture/with_site.py`, which serves `fixture/site` on 127.0.0.1:8711, with
`DDG_ALLOW_PRIVATE_URLS=1` so that `fetch_content` may read it, and with `HTTPS_PROXY` pointing at a closed
local port so that no request leaves the machine. `port.json` runs `python -m duckduckgo_mcp_server.server`
with the upstream venv's interpreter and the work directory first on `PYTHONPATH`. The SDK is not imported:
`sys.modules` of the serving port holds no `mcp`, `mcp_types` or `fastmcp` module.

## Cases

- `fetch_content`: real answers from the fixture site in the three parse modes, paging (the second page from
  the cache), text and JSON, plus 404, a non-HTTP URL, an unknown `ref://`, an unknown parse mode and backend.
- `search` needs html.duckduckgo.com, whose results change by the minute. It is covered by its failure path
  only: with the host unreachable it logs through the context (`notifications/message`, compared event by
  event) and returns its no-results text; also the unknown-backend answer and the validation errors.
- `expand_link`: `ref://` tokens exist only in live search results, so only the unknown-token answer is
  recorded.

Nothing differs between the two recordings of the original. No rules.

## Not verified

A successful search, a resolved `ref://` token, the curl backend (`curl_cffi` is not installed), PDF
extraction and the rate limiter. `--transport streamable-http` was started once: `initialize` answered, and
`--allowed-hosts example.test` let that Host through (200) and refused another (400). It is not part of the
replay.
