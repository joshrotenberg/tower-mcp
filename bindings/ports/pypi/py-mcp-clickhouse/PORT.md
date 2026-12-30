# mcp-clickhouse on tower-mcp

Origin: PyPI `mcp-clickhouse` 0.10.0 (https://github.com/ClickHouse/mcp-clickhouse), Apache-2.0 (`LICENSE`,
copied from the wheel). Framework of the original: FastMCP 4.2.12.

The package is 3,765 lines, so the port is `port.patch` against the installed package. `./apply.sh` writes
the runnable port to `bindings/ports/upstream/_work/py-mcp-clickhouse-port/` (git-ignored), which is what
`port.json` runs. Run it once after checkout.

Lines changed: +12 -13 (total 25; original 3765 lines, port 3764 lines)

## What changed

- Imports in `mcp_server.py`, `clients.py`, `queries.py`, `metadata.py` and `transport.py`: `fastmcp` →
  `tower_mcp.fastmcp` (`FastMCP`, `settings`, `Tool`, `Prompt`, `ToolError`, `get_context`), and
  `mcp.types.ToolAnnotations` → `tower_mcp.types.ToolAnnotations`.
- `auth.py`: the three imports of FastMCP's auth providers are replaced by one line of placeholders
  (`AuthProvider = TokenVerifier = object`). The functions that build those providers are untouched and are
  no longer reachable.
- `main.py`: the `http` and `sse` transports exit with a message. Upstream guards its HTTP app with FastMCP's
  auth providers and an ASGI middleware; neither is ported, and serving HTTP without them would be an
  unauthenticated database endpoint. **The port serves stdio only.**
- `transport.py` loses the `create_sse_app` import (only the refused SSE branch used it).

The tools, the query code, the chDB client and the prompt are as upstream.

`get_context()` in the binding always raises `RuntimeError`, which `clients.py` already treats as "no
request context". Upstream reads per-session client overrides from the context that way; they are set only by
its HTTP middleware, so on stdio nothing is lost.

## How it runs

`port.json` runs `python -m mcp_clickhouse.main` with the upstream venv's interpreter and the work directory
first on `PYTHONPATH`. Both entries enable chDB in memory and point the ClickHouse client at 127.0.0.1:8762,
where nothing listens. FastMCP and the SDK are not imported: after importing `mcp_clickhouse.main` and
calling a tool, `sys.modules` holds no `fastmcp`, `mcp` or `mcp_types` module.

## Cases

- `run_chdb_select_query`: real answers. A sequence creates and fills a table, then selects, aggregates,
  64-bit integers, arrays, maps, dates, nulls, non-ASCII text, an empty result, and two failing queries.
- `list_databases`, `list_tables`, `run_query` need a ClickHouse server. They are covered by the connection
  failure ("Error executing HTTP request"), by the checks made before any connection (a destructive statement,
  a malformed parameter name) and by the validation errors. **No successful call of these three is recorded.**
- The `chdb_initial_prompt` prompt, the lists and the protocol cases.

Nothing differs between the two recordings of the original. No rules.

## Not verified

- The three ClickHouse tools against a real server; the HTTP and SSE transports (refused); auth.
