# code-review-graph on tower-mcp

Origin: PyPI `code-review-graph` 2.4.0.1, MIT (`LICENSE`, copied from the wheel). Framework of the original:
standalone `fastmcp` 4.2.12.

The package is 86,657 lines, so the port is a patch. `./apply.sh` copies the installed package from
`bindings/ports/upstream/pypi/code-review-graph/.venv` to
`bindings/ports/upstream/_work/py-code-review-graph-port/` (git-ignored) and applies `port.patch`; that
directory is what `port.json` runs. Run it once after checkout.

Lines changed: +9 -6 (total 15; original 86657 lines, port 86660 lines)

## What changed

- Four import lines in `main.py` and `prompts.py`: `fastmcp` → `tower_mcp.fastmcp`.
- `main.py`, HTTP transport only: upstream passes a Starlette middleware (`LoopbackOriginGuard`) to
  `mcp.run(middleware=...)` to check `Host` and `Origin`. ASGI middleware is not carried by the binding, and
  the shim would have dropped it silently, so the port hands the same decision to the engine:
  `mcp.run(..., allowed_hosts=[localhost, 127.0.0.1, [::1], <--host>, <--allowed-host ...>])`.

## How it runs

`port.json` runs `python -m code_review_graph serve` (stdio) with the upstream venv's interpreter and the work
directory first on `PYTHONPATH`. `fastmcp` and `mcp` are not imported by the port (`sys.modules` checked after
importing the server module).

`start.sh` (used by `original.json` and `port.json` alike) preloads `frozen_clock.c`: the wall clock reads
2026-01-03T00:00:00Z, because several tools print the current time or an age computed from it.

## Cases

All 30 tools have hand-written valid calls that succeed against the fixture repository (30 of 30), plus the
synthesised invalid calls. The embedding tools are exercised without an embedding provider configured (their
"not available" answers); `apply_refactor_tool` only with an id that does not exist. Nothing leaves the
machine. No rules.

## Not verified by the replay

- The HTTP transport. Checked by hand on port 8781: no `Origin` → 200, `Origin: http://evil.example` → 403,
  `Host: evil.example:8781` → 400, `Host: localhost:8781` → 200. **Difference from upstream:** upstream's guard
  accepts any IP-address `Host` on a non-loopback bind; the engine takes a list of names, so on such a bind
  the address clients use must be given with `--allowed-host`. Upstream also compares the `Origin` port on
  loopback; the engine accepts any loopback origin.
- `CRG_TOOLS` / `--tools` (removes tools through `mcp.local_provider.remove_tool`): checked by hand that
  `tools/list` shrinks to the named tools; not in the replay.
- Everything outside the MCP server (the CLI's other commands, the VS Code extension data) is untouched.
