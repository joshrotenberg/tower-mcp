# mcp-server-calculator on tower-mcp

Origin: PyPI `mcp-server-calculator` 0.3.0 (https://github.com/githejie/mcp-server-calculator), MIT
(`LICENSE` is the wheel's). Framework of the original: the official SDK's `FastMCP` (mcp 1.30.0).

`mcp_server_calculator/` is the whole upstream package (3 files) with one line of `calculator.py` changed.

Lines changed: +1 -1 (total 2; original 63 lines, port 63 lines)

## What changed

- `calculator.py`: `from mcp.server.fastmcp import FastMCP` is `from tower_mcp.mcp.server.fastmcp import FastMCP`.

## How it runs

`port.json` runs `python -m mcp_server_calculator` with the upstream venv's interpreter, this directory on
`PYTHONPATH` and the tower-mcp wheel installed in that venv. An mcp 1.x server without `version=` reports the SDK's
version (1.30.0); the port reports that of the `mcp` package found installed next to the port (the binding reads the version from the package's `.dist-info` directory name and imports nothing); a server installed without that package passes `version="1.30.0"` to the constructor or sets `TOWER_MCP_SERVER_VERSION`. The SDK is not
imported: after `initialize`, `tools/list` and a call, `sys.modules` of the port holds no `mcp`, `mcp.*` or
`fastmcp` module.

## Cases

The one tool, `calculate`: arithmetic, functions and constants of `math`, a division by zero, a syntax
error, a name that is not allowed, plus the harness's own invalid calls. A number for the string and an
undeclared argument were tried too (the SDK refuses the first and drops the second; so does the port).
No rules.

## Needed from the binding

- The import path `tower_mcp.mcp.server.fastmcp`.
- An mcp 1.x server advertises `resources` and `prompts` and lists them empty when it has none; the port
  answered `-32601`. `SDK1Conventions` now has the engine attach its registries always.

## Not verified

The server has only stdio.
