# serena-agent on tower-mcp

Origin: PyPI `serena-agent` 2.1.0 (https://github.com/oraios/serena). The Serena application is
GPL-3.0-or-later, the bundled SolidLSP is MIT (`LICENSE` and `LICENSES/`, copied from the wheel). Framework of
the original: the official SDK's `MCPServer`, mcp 2.2.0.

Because of the licence the port is `port.patch` only: no file of Serena is copied into this repository.
`./apply.sh` writes the runnable port to `bindings/ports/upstream/_work/py-serena-agent-port/` (git-ignored),
which is what `port.json` runs. Run it once after checkout. The patch is a derived work of Serena and is
under GPL-3.0-or-later like the files it changes.

Lines changed: +10 -10 (total 20; original 26552 lines, port 26552 lines)

## What changed

Ten import lines, seven in `serena/mcp.py` and three in `serena/tools/tools_base.py`:

- `mcp.server.mcpserver` (the `server` module, `context`, `exceptions`, `server.Context`,
  `server.MCPServer`, `tools.base.Tool`, `utilities.func_metadata`) → the same paths under
  `tower_mcp.mcpserver`,
- `mcp.types.ToolAnnotations` and `mcp.Implementation` → `tower_mcp.types`.

Nothing else. Serena does not use the decorators: it builds its own `Tool` subclass per tool
(`SerenaFastMCPTool`, with `func_metadata` of the tool's `apply` method and an overridden `run` for parameter
aliases) and assigns them to `mcp._tool_manager._tools` inside the lifespan. The binding now has those
pieces (`tower_mcp/_sdk.py`).

## How it runs

`port.json` runs `serena.cli:top_level` (what the `serena` console script calls) with the upstream venv's
interpreter and the work directory first on `PYTHONPATH`:
`start-mcp-server --project ${FIXTURE}/repo --enable-web-dashboard false --open-web-dashboard false`,
`HOME=${TMPDIR}/home` so that Serena's own configuration (`~/.serena`) starts empty in every run. Both
entries are the same but for the interpreter line.

The binding keeps the conventions of the SDK release the original runs on, which it finds installed next to
the port (mcp 2.2.0, read from the name of the package's `.dist-info` directory; nothing is imported). A server
installed without `mcp` sets `TOWER_MCP_SDK_VERSION=2.2.0`. mcp 2.0 to 2.2
advertises `capabilities.experimental`, answers a failed `prompts/get` with code 0 and shows the rejected
input in validation errors; 2.4 does none of that.

The SDK is not imported: after `tools/list` and a `serena_repl` call that uses the language server, the
port's `sys.modules` holds no `mcp`, `mcp_types` or `fastmcp` module (checked at interpreter exit).

## Cases

The default context exposes three tools; the rest of Serena is reached through `serena_repl`.

- `activate_project`: by name, by path, an unknown project.
- `initial_instructions`: the manual. It carries a session id that differs per run; the harness marks it.
- `serena_repl`: 25 snippets on the fixture project: plain Python, `s.info`, files (`list_dir`, `read_file`,
  `find_file`, `search_for_pattern`, `create_text_file`), the Python language server (`get_symbols_overview`,
  `find_symbol`, `find_referencing_symbols`, `get_diagnostics_for_file`, `rename_symbol`), edits, memories, a
  shell command, the configuration, and three failing snippets.

3 of 3 tools have valid calls that succeed. No rules.

The configuration snippet drops the line `Serena version: 2.1.0-<commit>-dirty`: Serena puts the HEAD commit
of the git checkout its package sits in into its version, which here is this repository. With the line, the
recording stops matching at every commit of this repository (seen once: recorded at one HEAD, replayed at the
next, for the original as much as for the port).

## Not verified

- The web dashboard (switched off in both entries), the SSE and streamable-HTTP transports, other contexts and
  modes than the default, the JetBrains backend.
- `serena_repl` results that depend on Pyright beyond the five operations above.
