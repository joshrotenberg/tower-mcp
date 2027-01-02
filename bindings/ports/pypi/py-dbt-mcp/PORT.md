# dbt-mcp on tower-mcp

Origin: PyPI `dbt-mcp` 2.10.4 (https://github.com/dbt-labs/dbt-mcp), Apache-2.0 (`LICENSE` is the wheel's).
Framework of the original: the official SDK's `FastMCP` (mcp 1.30.0), subclassed (`DbtMCP`) with its own
`list_tools` and `call_tool`, and with the SDK's `Tool` objects built and edited by hand.

The upstream package is over 3,000 lines, so the port is `port.patch` plus `apply.sh`. `apply.sh` copies the
package `dbt_mcp` from the upstream venv's site-packages to `bindings/ports/upstream/_work/py-dbt-mcp-orig`
and `-port`, and applies the patch to the second.

Lines changed: +22 -22 (total 44; original 16607 lines, port 16607 lines)

## What changed

Twenty-two import lines in 15 files: every import of the server role (`mcp.server.fastmcp`,
`mcp.server.fastmcp.tools.base`, `mcp.server.fastmcp.utilities.func_metadata`, `mcp.server.lowlevel.server`,
`mcp.types`) has `tower_mcp.` in front. No other line: `DbtMCP`, the tool registration with its argument
models set to `extra="forbid"`, the `adapt_context` signatures, the toolset filtering per request and the
usage tracking run as upstream.

Three imports in `proxy/tools.py` are left on the real SDK on purpose: `from mcp import ClientSession`,
`mcp.client.streamable_http` and `mcp.shared.message`. They are the MCP *client* that dbt-mcp uses to reach
dbt's remote MCP server, which the binding does not replace.

## How it runs

`./apply.sh`, then `port.json` runs `python -c "from dbt_mcp.main import main; main()"` (the `dbt-mcp`
console script) with the upstream venv's interpreter and the `-port` directory on `PYTHONPATH`, the same
environment as the original (`DBT_PROJECT_DIR` and `DBT_PROFILES_DIR` are the fixture, `DBT_PATH` the venv's
`dbt`, the platform toolsets disabled). The original reports the SDK's version (1.30.0); the port reports that of
the `mcp` package found installed next to the port (the binding reads the version from the package's `.dist-info` directory name and imports nothing); a server installed without that package passes `version="1.30.0"` to the constructor or sets `TOWER_MCP_SERVER_VERSION`.

The SDK and the server role: because of the client imports above, `import mcp` runs, and the SDK's
`mcp/server/__init__.py` imports `mcp.server.fastmcp` on its own. So `sys.modules` of the port does hold
`mcp.server.fastmcp` and `mcp.server.lowlevel`. They are not used: at exit, after `initialize`, `tools/list`
and a call, the process held no instance of the SDK's `FastMCP`, lowlevel `Server` or `ServerSession`
(counted with `gc`), and five of the binding's `FastMCP` (dbt-mcp builds one per toolset and one that
serves). This is weaker than the "not imported" the other ports can state.

## Cases

`fixture/` is a dbt project on duckdb: a seed `colors`, models `one` and `two`, three data tests. All 13
tools have valid calls with real results, hand-written and from the harness, plus the invalid calls. No
rules.

- `build`, `run`, `test`, `compile`, `parse`, `docs`, `list`, `show`, `clone` run the real `dbt` in the
  fixture (copied per run by the harness). dbt prints timestamps and timings: ten answers differ between
  the two recordings of the original and the harness excuses the changing tokens (`unstable-in-original`).
- `get_lineage_dev` and `get_node_details_dev` read the project's manifest.
- `search_product_docs` and `get_product_doc_pages` fetch from docs.getdbt.com, and
  `resources/read ui://dbt-mcp/get-lineage` fetches a 1.7 MB page from dbt's CDN (it makes `session.jsonl`
  1.9 MB). These three need the network and replay only as long as those pages do not change; they were
  the same in both recordings and in the replay.
- `run` with `vars: "{\"k\": 1}"` is an error in the original: the SDK decodes JSON found in a string for
  a `str | None` parameter and then refuses the dict. The port does the same. `vars: "k: 1"` runs.

The platform toolsets (semantic layer, discovery, admin API, SQL, remote/proxied tools) need a dbt Platform
account. They are disabled in the recording and not covered at all, error paths included.

## Needed from the binding

All in `bindings/python/python/tower_mcp/` (`_sdk1.py` is new):

- A subclass of the 1.x `FastMCP` that overrides `list_tools` or `call_tool` answers `tools/list` and
  `tools/call` with them (through the core's `rawMethods`): the listed tools are what `list_tools()`
  returns, an exception from `call_tool` is an `isError` result with its text, arguments that are not an
  object are `-32602`.
- `get_context()` inside a request (and `ValueError` from `.request_context` outside one);
  `FastMCP[...]` in annotations; `FastMCP(tools=[...])` and `add_tool` with `Tool` objects of another server.
- The tool manager's `Tool` for 1.x: `parameters` can be assigned, and `fn_metadata.arg_model` is the model
  calls are validated with, so changing its config in place and `model_rebuild(force=True)` take effect.
  Validation errors of that model show the rejected input, as in 1.x.
- A function whose `__signature__` was assigned (dbt-mcp's `adapt_context` wrappers take `*args, **kwargs`)
  is described by that signature.
- A dataclass return type: a field with a `default_factory` is `required` in the `outputSchema`, as 1.x
  derives it.
- JSON inside a string is decoded for every parameter not declared exactly `str` when the argument model
  validates (the SDK's rule).
- Import paths `tower_mcp.mcp.server.fastmcp.tools.base`, `.utilities.func_metadata`,
  `tower_mcp.mcp.server.lowlevel.server` (`LifespanResultT`), and `ContentBlock` and `Tool` in
  `tower_mcp.mcp.types`.

## Not verified

- Everything that needs dbt Platform credentials (see above), including the proxied remote tools, which are
  the reason the SDK's client is still imported.
- The MCP Apps resource was read, not rendered.
- Only stdio; `MCP_TRANSPORT=streamable-http` / `sse` were not run.
- The usage tracking and the reading of the client's name (`client_params`) run in the port inside
  upstream's own `try/except`; with `DO_NOT_TRACK=1` nothing is sent, so what would be sent was not compared.
