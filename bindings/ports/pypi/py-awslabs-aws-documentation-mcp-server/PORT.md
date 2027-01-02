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
and the work directory first on `PYTHONPATH`.

Both entries start through `cassette/run.py`, which starts `cassette/stub.py` as a local HTTPS proxy (first
free port of 8900-8949), sets `HTTPS_PROXY` to it and `SSL_CERT_FILE` to a throwaway CA made with `openssl`
in the run's temp directory, and then becomes the server. The server's URLs are fixed in its code, so the
stub takes the place of the three hosts behind the proxy: it accepts `CONNECT` for docs.aws.amazon.com,
proxy.search.docs.aws.com and api.contentrecs.docs.aws.com, answers the TLS session itself and replies from
`cassette/cassette.json`. The cassette holds real answers of those hosts, recorded once on 2026-12-30
(`DOCS_RECORD=1` in the environment forwards what is missing and saves it): status, content type, redirect
target and body, keyed by method, URL without the `session` parameter (a uuid4 the server draws at start),
`Accept` header and request body. A request that is not in the cassette gets status 502. The original and
the port read the same cassette through the same launcher; the server code is not changed for it, and
`cassette/` is not part of the port or of the line count. It needs `python3` and `openssl` on the PATH.

The SDK is not imported: after a `tools/list` over stdio the
port's `sys.modules` holds no `mcp`, `mcp_types` or `fastmcp` module (checked at interpreter exit).

## Cases

All five tools call docs.aws.amazon.com or the AWS documentation search and recommendation APIs. **The valid
calls exercise recorded remote responses, not the live service**, for the original and for the port alike:
nothing leaves the machine during a recording or a replay.

- `read_documentation`, `read_sections`, `search_table`: the S3 bucket-naming page and the S3 endpoints table
  of the General Reference, with paging, a missing section, a query without matches, and a page that does
  not exist (the recorded redirect, followed by the server).
- `search_documentation`, `recommend`: fixed queries, answered with the recorded search results and
  recommendations. `search_documentation` has `"auto": false`: the harness's synthesised query (`replay`)
  is not in the cassette.

Every tool has valid calls answered from real, recorded content (5 of 5) and the synthesised invalid calls.
The two recordings of the original are identical (no request is marked unstable). No rules.

## Not verified

- `server_aws_cn.py` (the `AWS_DOCUMENTATION_PARTITION=aws-cn` variant) is ported by the same one-line change
  and not replayed.
- The live service in the final runs. The cassette is what AWS answered on 2026-12-30; if AWS changes a
  page, the search results or the shape of an answer, this replay does not notice. Before the cassette, the
  port matched the original against the live hosts except where the live search answers moved between the
  recording and the replay (`bindings/ports/STATUS.md`, "Integration rerun").
- Everything the server would do differently without a proxy (connection reuse, the real hosts' TLS).
