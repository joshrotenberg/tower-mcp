# mcp-brasil on tower-mcp

Origin: PyPI `mcp-brasil` 0.16.0, MIT (`LICENSE` and `NOTICE`, copied from the wheel). Framework of the
original: standalone `fastmcp` 4.2.12.

The package is 52,233 lines in 140 files that import the framework, so the port is a patch. `./apply.sh`
copies the installed package from `bindings/ports/upstream/pypi/mcp-brasil/.venv` to
`bindings/ports/upstream/_work/py-mcp-brasil-port/` (git-ignored) and applies `port.patch`; that directory is
what `port.json` runs. Run it once after checkout.

Lines changed: +159 -152 (total 311; original 52233 lines, port 52240 lines)

## What changed

- Import lines in 140 files: `fastmcp...` → `tower_mcp.fastmcp...`, `import mcp.types as mt` →
  `import tower_mcp.types as mt`.
- `_shared/auth.py` (+7): `MCP_BRASIL_AUTH_MODE` of `static`, `oauth` or `multi` builds one of FastMCP's auth
  providers, which the binding does not carry (and the shim ignores `auth=`). The port **refuses to start**
  with those modes instead of serving HTTP without the authentication that was asked for. `none` (the
  default) is unchanged.

## FastMCP features the server uses

Mounting about 70 feature servers under namespaces (`mount`), server and feature lifespans combined with `|`,
a tool-call middleware (tolerant arguments), `BM25SearchTransform` (only pinned tools plus `search_tools` and
`call_tool` are listed; the other ~480 stay callable), tags, server `icons` and `website_url`. All of these
are served by the binding's `tower_mcp.fastmcp` surface; see `bindings/python/README.md`.

## How it runs

`port.json` runs `python -m mcp_brasil.server` (stdio) with the upstream venv's interpreter and the work
directory first on `PYTHONPATH`. `fastmcp` and `mcp` are not imported by the port (`sys.modules` checked after
importing `mcp_brasil.server`).

Both entries set `HOME` to a temporary directory, point every proxy variable at a closed local port and set
`MCP_BRASIL_HTTP_MAX_RETRIES=0`, so no request leaves the machine. `start.sh` preloads `frozen_clock.c` (the
wall clock reads 2026-01-03T00:00:00Z) because the `redator_*` tools print today's date.

## Cases

The server lists 7 tools; each has valid calls that succeed (7 of 7) and the synthesised invalid calls.

- `listar_features`, `recomendar_tools`, `listar_datasets_disponiveis`, `search_tools`: local, real answers.
- `call_tool`: reaches the hidden tools. The local `redator_*` tools give real answers; the data tools
  (IBGE, Bacen, Câmara, ...) are covered **only by their network-failure path**, since every one of them
  calls a public Brazilian API.
- `executar_lote`: batches of the same, so local tools for real and data tools by the failure path.
- `planejar_consulta`: needs an LLM key; covered only by its "no key configured" answer.
- The 5 prompts with arguments.

No rules.

## Not ported / not verified

- Authentication modes other than `none` (refused, see above).
- `custom_route` (`/health`, `/logo.png`) is accepted and **not served**: the binding's HTTP transport has no
  custom routes.
- The HTTP transport as a whole is not in the replay.
- `MCP_BRASIL_TOOL_SEARCH=code_mode` (experimental CodeMode transform): the surface has no such module, so
  the server takes upstream's own fallback to BM25 and logs upstream's warning. Only the default (`bm25`) is
  replayed; the other values of that setting are not tested.
- Of the ~480 hidden tools, only a handful are called (through `call_tool`); their schemas are compared only
  where `search_tools` returns them.
