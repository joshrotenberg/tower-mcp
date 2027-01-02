# awslabs.aws-iac-mcp-server on tower-mcp

Origin: PyPI `awslabs.aws-iac-mcp-server` 1.0.27 (https://github.com/awslabs/mcp, `src/aws-iac-mcp-server`),
Apache-2.0 (`LICENSE` and `NOTICE`, copied from the wheel). Framework of the original: FastMCP 3.4.18.

The package is 6,253 lines, so the port is `port.patch` against the installed package. `./apply.sh` writes
the runnable port to `bindings/ports/upstream/_work/py-awslabs-aws-iac-mcp-server-port/` (git-ignored), which
is what `port.json` runs. Run it once after checkout.

Lines changed: +8 -8 (total 16; original 6253 lines, port 6253 lines)

## What changed

Eight import lines in `server.py`, `client/mcp_proxy.py` and `client/aws_knowledge_client.py`:

- `fastmcp.FastMCP` → `tower_mcp.fastmcp.v3.FastMCP` (FastMCP 3.x's conventions),
- `fastmcp.server.proxy.ProxyClient`, `fastmcp.tools.Tool`, `fastmcp.client.Client` and
  `fastmcp.client.client.CallToolResult` → the same names under `tower_mcp.fastmcp`,
- `mcp.types.TextContent` → `tower_mcp.types.TextContent`.

Nothing else. The server still calls the AWS Knowledge MCP server for its search tools and still re-serves
that server's `aws___read_documentation` tool as `read_iac_documentation_page`
(`FastMCP.as_proxy(ProxyClient(url)).get_tool(...)`, `Tool.from_tool(...)`); the binding's small client and
tool proxy do that now.

## How it runs

Both entries start through `knowledge/run.py`, which starts `knowledge/stub.py` on a free local port, sets
`KNOWLEDGE_MCP_ENDPOINT` to it and then becomes the server. The stub answers from `knowledge/cassette.json`:
real answers of https://knowledge-mcp.global.api.aws, recorded once (`KNOWLEDGE_RECORD=<url>` records what is
missing), keyed by method and params. A request that is not in the cassette gets a JSON-RPC error that says
so. Without it the search results differ between two runs minutes apart, and the replay would need the
network. The original and the port read the same cassette; neither is special-cased.

`port.json` runs `python -m awslabs.aws_iac_mcp_server.server` with the upstream venv's interpreter and the
work directory first on `PYTHONPATH`. The server has no version of its own, so FastMCP reports its own
(3.4.18) and the port reports that of the `fastmcp` package found installed next to the port (the binding reads the version from the package's `.dist-info` directory name and imports nothing); a server installed without that package passes `version="3.4.18"` to the constructor or sets `TOWER_MCP_SERVER_VERSION`. `AWS_ACCESS_KEY_ID` / `AWS_SECRET_ACCESS_KEY` are set to the word `replay` in both entries so that
no real credential of the machine is used. FastMCP and the SDK are not imported: after importing the server,
building the proxied tool and calling a search tool, `sys.modules` holds no `fastmcp`, `mcp` or `mcp_types`
module.

## Cases

- `validate_cloudformation_template` (cfn-lint) and `check_cloudformation_template_compliance` (cfn-guard):
  real answers for a clean template, a template with several mistakes, a JSON template with regions and
  ignored rules, unparseable and empty input.
- `get_cloudformation_pre_deploy_validation_instructions`, `cdk_best_practices`: real answers.
- `search_cdk_documentation`, `search_cloudformation_documentation`, `search_cdk_samples_and_constructs`:
  real answers of the Knowledge server, from the cassette.
- `read_iac_documentation_page` (proxied): one page truncated, a batch continuing at an offset, a URL outside
  the allow-list, a missing page, an empty batch, wrong shapes: all the Knowledge server's own answers, from
  the cassette.
- `troubleshoot_cloudformation_deployment` needs AWS credentials and a deployed stack. **Only its failure is
  recorded** (the status-error answer when CloudFormation cannot be reached) plus the validation errors. Its
  text contains the local proxy port, so the two recordings of the original differ there and the harness
  leaves those two requests out of the comparison by itself.

No rules.

## Not verified

- A successful `troubleshoot_cloudformation_deployment`.
- The live Knowledge server in the final run. Against the live server, before the cassette, 40 of 42 requests
  matched: one difference was a tool description (a docstring rule since fixed in the binding), the other a
  search whose live results had changed between the recording and the replay.
- The binding's client against anything but this server and the binding's own tests: it speaks streamable
  HTTP only, and handles `initialize`, `tools/list` and `tools/call`.
