# mcp-server-git on tower-mcp

Origin: PyPI `mcp-server-git` 2026.12.25 (https://github.com/modelcontextprotocol/servers, `src/git`), MIT
(`LICENSE`, copied from the wheel). Framework of the original: the official SDK's `MCPServer` (mcp 2.4.1).

`mcp_server_git/` is the whole upstream package (4 files, 2,225 lines) with `server.py` and `transport.py`
changed.

Lines changed: +9 -25 (total 34; original 1979 lines, port 1963 lines)

## What changed

- `server.py`: five import lines (`tower_mcp.mcpserver`, `.exceptions`, `.context`, `tower_mcp.types`). The
  `reject_unknown_tools` middleware passed as `middleware=[...]`, the 15 tools, the 2 prompts and the
  `MCPError(INVALID_PARAMS)` they raise are as upstream.
- `transport.py`: `server.run_http_async(host=..., port=...)` instead of the SDK's ASGI app under uvicorn; the
  engine makes the localhost Origin check, so `LocalhostOriginMiddleware` and its imports are gone.

## How it runs

Both entries start through `fixture/setup_repo.sh`, which builds the repository in the run's fixture copy
(four commits on `main`, a `feature` branch, a tag, a remote, one staged file, one modified file, one
untracked file; fixed identity and dates) and then runs the server with `-r ${FIXTURE}/repo`. It also sets
`GIT_AUTHOR_DATE` / `GIT_COMMITTER_DATE` for the server, so the commits made by `git_commit` and `git_merge`
have the same hashes in every run. A repository cannot be stored as fixture files (a nested `.git`), which is
why it is built.

`port.json` runs `python -m mcp_server_git` with the upstream venv's interpreter and this directory first on
`PYTHONPATH`. The SDK is not imported: `sys.modules` of the serving port holds no `mcp`, `mcp_types` or
`fastmcp` module.

## Cases

All 15 tools with at least one successful call, in an order that keeps the repository usable:
`$sequence` reads the initial dirty state and stages the modified file; then per tool: status, the three
diffs, `git_diff_summary` (structured output), a commit, add, reset, log (count and time filters), two new
branches, checkouts (branch, tag, back), a refused fast-forward, a merge commit, show, branch listings,
remote. Error paths: paths outside the repository, unknown refs, flag injection, values below the schema
minimum, wrong enum value. Both prompts with and without `target`, and their `-32602` errors. Nothing differs
between the two recordings of the original. No rules.

## Not verified

`--transport streamable-http` was started once and answered `initialize`; it is not part of the replay.
The server unconfined (without `-r`) was not recorded.
