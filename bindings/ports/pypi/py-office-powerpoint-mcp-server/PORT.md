# office-powerpoint-mcp-server on tower-mcp

Origin: PyPI `office-powerpoint-mcp-server` 2.0.7 (https://github.com/GongRzhe/Office-PowerPoint-MCP-Server),
MIT (`LICENSE` is the wheel's). Framework of the original: the official SDK's `FastMCP` (mcp 1.30.0).

The upstream sources are over 3,000 lines, so the port is `port.patch` plus `apply.sh`. `apply.sh` copies
`ppt_mcp_server.py`, `slide_layout_templates.json`, `tools/` and `utils/` from the upstream venv's
site-packages to `bindings/ports/upstream/_work/py-office-powerpoint-mcp-server-orig` and `-port`, and
applies the patch to the second.

Lines changed: +16 -16 (total 32; original 8901 lines, port 8901 lines)

## What changed

Sixteen import lines in `ppt_mcp_server.py` and the modules of `tools/`:
`from mcp.server.fastmcp import FastMCP` is `from tower_mcp.mcp.server.fastmcp import FastMCP`, and
`from mcp.types import ToolAnnotations` is `from tower_mcp.mcp.types import ToolAnnotations`. Nothing else.

## How it runs

`./apply.sh`, then `port.json` runs `python -c "from ppt_mcp_server import main; main()"` (the package's
console script) with the upstream venv's interpreter and the `-port` directory on `PYTHONPATH`.
The original reports the SDK's version (1.30.0); the port reports that of the `mcp` package found installed next to the port (the binding reads the version from the package's `.dist-info` directory name and imports nothing); a server installed without that package passes `version="1.30.0"` to the constructor or sets `TOWER_MCP_SERVER_VERSION`. The SDK is not imported: after
`initialize`, `tools/list` and a call, `sys.modules` of the port holds no `mcp`, `mcp.*` or `fastmcp` module.

## Cases

All 37 tools have hand-written valid calls, in an order that builds a deck: a presentation `deck` with two
slides, text, bullets, a table, shapes, a chart, a picture (`fixture/picture.png`), a font
(`fixture/boxes.ttf`, made with fontTools for this port), templates, transitions, hyperlinks, then
`save_presentation` to `${FIXTURE}/deck.pptx` and `open_presentation` of it. The harness adds the invalid
calls. No rules; no request was unstable.

- `add_connector`: every valid call returns the tool's own error text in the original
  (`MSO_CONNECTOR_TYPE has no attribute 'CURVED'`, a fault of the server with the installed python-pptx),
  and the port returns the same. Its working path is not covered.
- The arguments of the `apply_picture_effects` case are written in sorted key order in `cases.json`. The
  tool applies its effects in the order of the arguments it receives, `record` sends the keys in the order
  of `cases.json` and `replay` sends them sorted (the session file is written with sorted keys), so with
  another order the port is asked something else than the original was. This is a property of the harness,
  reported to the orchestrator; no normaliser or rule was added.

## Needed from the binding

- The import paths `tower_mcp.mcp.server.fastmcp` and `tower_mcp.mcp.types`.
- python-pptx lengths are `Emu`, a subclass of `int`. Without pydantic's serialiser the binding said
  "cannot convert Emu to JSON"; `_own_plain` now writes an int, str or float subclass as its base value.
- The empty `resources` / `prompts` lists of mcp 1.x (see py-mcp-server-calculator).

## Not verified

`--transport http` / `sse` of the server (the replay is stdio). The saved `.pptx` files of the original and
of the port were not compared byte by byte; what the tools report about them is.
