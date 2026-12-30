# awslabs.aws-documentation-mcp-server on tower-mcp

Origin: PyPI `awslabs.aws-documentation-mcp-server` 1.2.8 (https://github.com/awslabs/mcp,
`src/aws-documentation-mcp-server`), Apache-2.0 (`LICENSE` and `NOTICE`, copied from the wheel). Framework of
the original: the official SDK's `MCPServer`, mcp 2.4.1.

The package is 2,416 lines, so the four changed files are here as full copies under `awslabs/`. `./apply.sh`
copies the installed package to `bindings/ports/upstream/_work/py-awslabs-aws-documentation-mcp-server-port/`
(git-ignored) and puts these four files over it; that directory is what `port.json` runs. Run it once after
checkout.

Lines changed: +4 -4 (total 8; original 2416 lines, port 2416 lines)

## What changed

Four import lines, one each in `server_aws.py`, `server_aws_cn.py`, `server_utils.py` and `util.py`:

- `from mcp.server.mcpserver import Context, MCPServer` → `from tower_mcp.mcpserver import ...`,
- `from mcp.server.mcpserver.exceptions import ToolError` → `from tower_mcp.mcpserver.exceptions import ToolError`.

Nothing else.

## How it runs

`port.json` runs `python -m awslabs.aws_documentation_mcp_server.server` with the upstream venv's interpreter
and the work directory first on `PYTHONPATH`. The SDK is not imported: after a `tools/list` over stdio the
port's `sys.modules` holds no `mcp`, `mcp_types` or `fastmcp` module (checked at interpreter exit).

## Cases

All five tools call docs.aws.amazon.com or the AWS documentation search API, so every valid call is a **live
network call**, for the original and for the port alike:

- `read_documentation`, `read_sections`, `search_table`: the S3 bucket-naming page and the S3 endpoints table
  of the General Reference, with paging, a missing section, a query without matches.
- `search_documentation`, `recommend`: fixed queries. `search_documentation` has `"auto": false`: the
  harness's synthesised query (`replay`) gave results whose order moved between recordings by more than the
  two recording runs caught.

Every tool has valid calls with real answers (5 of 5) and the synthesised invalid calls. No rules.

## Not verified

- `server_aws_cn.py` (the `AWS_DOCUMENTATION_PARTITION=aws-cn` variant) is ported by the same one-line change
  and not replayed.
- The answers are the live service's: a later replay against this recording can differ where AWS changed a
  page. `check-port --rerecord` records again.
