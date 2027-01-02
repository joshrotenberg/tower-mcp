# jupyter-mcp-server on tower-mcp

Origin: PyPI `jupyter-mcp-server` 2.3.10 (https://github.com/datalayer/jupyter-mcp-server), BSD-3-Clause
(`LICENSE`, copied from the wheel). Framework of the original: the official SDK's `MCPServer`, mcp 2.4.1.

The package is 18,971 lines, so the port is `port.patch` against the installed package. `./apply.sh` writes
the runnable port to `bindings/ports/upstream/_work/py-jupyter-mcp-server-port/` (git-ignored), which is what
`port.json` runs. Run it once after checkout.

Lines changed: +27 -27 (total 54; original 18971 lines, port 18971 lines)

**Read "Not ported" below before counting this server as done.** The replayed session matches; two things
the original does are outside it and do not work in the port.

## What changed

27 import lines in 17 files, nothing else:

- `mcp.server.MCPServer`, `mcp.server.mcpserver` (`Context`, `Extension`, `UserMessage`, `exceptions`) →
  `tower_mcp.mcpserver`,
- `mcp.server.extension` → `tower_mcp.mcpserver.extension`, `mcp.server.subscriptions` →
  `tower_mcp.mcpserver.subscriptions`, `mcp.server.auth.provider.AccessToken` →
  `tower_mcp.mcpserver.auth.AccessToken`, `mcp.shared.exceptions.MCPError` →
  `tower_mcp.mcpserver.exceptions.MCPError`,
- `mcp.types` → `tower_mcp.types`.

The server subclasses `MCPServer` and overrides `list_tools` (sorted by name), `call_tool` (puts the reason
back into the error text of a crashed tool, checks scopes), `read_resource` and `get_prompt` (scope checks);
passes three `Extension`s (their settings are advertised, their `intercept_tool_call` wraps every call:
revalidation by ETag works, see below); registers handlers for `logging/setLevel`, `resources/subscribe` and
`resources/unsubscribe` on `mcp._lowlevel_server`; and reads `mcp._tool_manager`. The binding now has those
pieces (`tower_mcp/_sdk.py`, `MCPServer` in `_frameworks.py`).

## How it runs

Both entries start through `launch.py`, which starts a Jupyter server of its own for the run (the upstream
venv's `jupyter_server`, port 8721, token `fixture`, serving the fixture copy), then the MCP server on its
stdin and stdout, and ends the Jupyter server with it. Every run therefore starts from the same notebook
(`fixture/nb.ipynb`). The shared fixture on port 8302 is not used. Two replays of this server cannot run at
the same time (one port).

`port.json` runs `python -m jupyter_mcp_server start --transport stdio --jupyter-url http://127.0.0.1:8721
--jupyter-token fixture` with the upstream venv's interpreter and the work directory first on `PYTHONPATH`.

**The SDK is in the process, and not as the MCP server.** `jupyter_mcp_server/extensions.py` imports
`reactor_mcp_server` (a dependency, a separate distribution by the same vendor, not part of this port),
and `reactor_mcp_server` imports `mcp` (`mcp.server.mcpserver.MCPServer`, `mcp.server.auth...`, `mcp.types`)
at import time: after a session the port's `sys.modules` holds 135 `mcp` / `mcp_types` modules. No file of
the ported package imports `mcp` on the stdio path, and the object that serves is
`MCPServerWithCORS → ScopedMCPServer → tower_mcp._frameworks.MCPServer → tower_mcp.Server`. One import of
`mcp` remains in the ported source, inside `MCPServerWithCORS.streamable_http_app` (HTTP only, see below).

## Cases

`cases.json` connects the fixture notebook and runs two cells (`$sequence`), then calls every tool with
hand-written arguments in an order that keeps the notebook's state known, reads the notebook, a cell and an
output through the three resource templates, and gets the `jupyter_cite` prompt.

- 18 of 19 tools have a valid call that succeeds (cells executed on a real kernel, an image output, an
  error raised in the kernel, inserts, edits, moves, deletes, restart, a second notebook created).
- `connect_to_jupyter` is covered **by its refusal only**: the `jupyter.connect` capability is off by
  default and the tool says so.
- Kernel ids and clock times differ per run (`use_notebook`, `list_kernels`, `list_notebooks`, `list_files`,
  the notebook resource); the harness marks those places itself.

No rules.

## Not ported

- **The tasks extension is advertised and not served.** `initialize` lists `io.datalayer/tasks` as the
  original does. `tasks/get`, `tasks/list`, `tasks/cancel` and `tasks/result` answer `-32601` (the original
  answers them), and a `tools/call` with `task` is refused by the engine (`-32602 Tool '...' does not support
  async tasks`; the original creates a task). The engine has no way to give a method to the application:
  see `bindings/ENGINE_PROPOSALS.md` ("What `jupyter-mcp-server` and `serena-agent` needed").
- **The streamable-HTTP transport and the Jupyter Server extension mode.** Both build on the SDK's Starlette
  application (`streamable_http_app()`, CORS, the management routes `/api/connect`, `/api/stop`,
  `/api/healthz`, the OAuth of `reactor_mcp_server`). `--transport streamable-http` cannot work in the port: `MCPServer` here has no `streamable_http_app` for
  the server's override to call (read from the code; not run).
- `logging/setLevel` is answered by the engine, which keeps the level; the server's own handler (a level per
  session in `client_logging`) is not called.

## Not verified

- Revalidation (`io.datalayer/revalidation`) is outside the replay, because a case cannot carry `_meta`.
  By hand: `read_notebook` with the ETag of the previous answer in `_meta` returns the *not modified* answer
  (`content: []`, `notModified: true`) from the port as from the original.
- `notifications/resources/updated` after `resources/subscribe`. The server's handler is called and keeps the
  subscription (any URI, as in the original); by hand, neither the original nor the port sent a notification
  over stdio after an edit of a subscribed notebook, so delivery was not seen from either.
- Progress and log notifications of long cell executions; the `datalayer` and JupyterLab-tools providers;
  scope checks (they need an authenticated HTTP caller).
