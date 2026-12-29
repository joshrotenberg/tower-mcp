# Upstream servers for the tower-mcp port-and-replay check

Fifty real open-source MCP servers, installed at pinned versions and probed over stdio without any account,
API key or paid service: the 20 selected PyPI servers, the 20 selected npm servers, and 5 spares for each.

- `servers.json` is the array of 40 selected servers; `spares.json` is the array of 10 spares (same schema).
- `probe/<id>.jsonl` holds the raw stdout of `initialize`, `tools/list`, `resources/list`,
  `resources/templates/list` and `prompts/list`; `probe/<id>.call.jsonl` holds the raw stdout of a few smoke
  `tools/call`s. All 50 servers answered `initialize` and every smoke call returned a non-error result on
  2026-12-29.
- `tools/` holds the scripts that produced all of this.
- The installs live in `bindings/ports/upstream/` (git-ignored, 9.6 GB). Nothing there is committed.

Data collected 2026-12-29.

## Decisions the maintainer should confirm

1. **`MCPServer` counts as FastMCP.** The official `mcp` SDK 2.x renamed `FastMCP` to
   `mcp.server.mcpserver.MCPServer` (`mcp/server/fastmcp.py` in 2.x only raises an error pointing at the migration
   guide). Nine of the 20 PyPI picks use that class, six use the standalone `fastmcp` 3.x/4.x package and five use
   the 1.x `mcp.server.fastmcp.FastMCP`. Likewise the TypeScript SDK 2.x is split into `@modelcontextprotocol/server`
   / `node` / `core`; servers on either `@modelcontextprotocol/sdk` 1.x or `@modelcontextprotocol/server` 2.x are
   accepted.
2. **Servers that need a free local service are included when the service could be stood up here**:
   `postgres-mcp` and `@modelcontextprotocol/server-postgres` (local PostgreSQL 16), `jupyter-mcp-server` (local
   Jupyter from its own venv), `dbt-mcp` (local dbt-core + DuckDB), `@playwright/mcp` and `chrome-devtools-mcp`
   (system Chrome), `tlaplus-mcp` (system Java). Servers that need an application that is not installed (Blender,
   Godot, KiCad, FreeCAD, Unity, Lean, MongoDB, Neo4j, OpenSearch, Meilisearch, Airflow) were left out; see the
   rejected tables. Under a stricter reading ("no external service at all") the three database/Jupyter picks drop
   out and the first spares move up.
3. **Three PyPI picks do not run as published** and are staged with one extra constraint:
   `office-powerpoint-mcp-server` (`mcp<2`), `chroma-mcp` (`pydantic<2.12`), and among the spares `pdf-tools-mcp` and
   `osm-mcp-server` (`mcp<2`). Their own pins let a newer, incompatible dependency in.
4. **Keyless subsets**: `dbt-mcp` (13 of ~50 tools), `mcp-clickhouse` (1 of 4), `awslabs.aws-iac-mcp-server` (8 of
   9), `mcp-brasil` (50 of 73 feature packs), `n8n-mcp` (documentation tools only). The exact subsets are in each
   entry's `keyless_notes`.
5. **Weak picks to swap first if ports hit blockers**: `@react-grab/mcp` (1 tool, no licence/repository field in
   package.json, bundle only), `@shopify/dev-mcp` (bundle only, no repository field), `@playwright/mcp` (server code
   is inside playwright-core's bundle), `serena-agent` and `basic-memory` (70k and 138k LOC, copyleft),
   `next-devtools-mcp` (useful answers need a running Next dev server).
6. **Copyleft**: `serena-agent` (GPL-3.0-or-later), `basic-memory` (AGPL-3.0-or-later), `@drawio/mcp`
   (AGPL-3.0-only). Ports of these inherit the licence.

## Selected: PyPI (ranked by pypistats `last_month`, mirrors excluded)

| # | package | version | downloads/month | licence | tools / resources / prompts | framework | LOC |
|---|---|---|---:|---|---|---|---:|
| 1 | `mcp-server-fetch` | 2026.12.25 | 804,430 | MIT | 1 / 0+0 / 1 | mcp SDK `MCPServer`, mcp 2.4.1 | 3,568 |
| 2 | `postgres-mcp` | 0.4.0 | 572,124 | MIT | 9 / 0+0 / 0 | mcp SDK `FastMCP`, mcp 1.30.0 | 7,751 |
| 3 | `mcp-server-time` | 2026.12.25 | 558,893 | MIT | 3 / 0+0 / 0 | mcp SDK `MCPServer`, mcp 2.4.1 | 692 |
| 4 | `mcp-server-git` | 2026.12.25 | 460,734 | MIT | 15 / 0+0 / 2 | mcp SDK `MCPServer`, mcp 2.4.1 | 2,225 |
| 5 | `code-review-graph` | 2.4.0.1 | 362,543 | MIT | 30 / 0+0 / 5 | `fastmcp`, fastmcp 4.2.12 | 96,505 |
| 6 | `mcp-clickhouse` | 0.10.0 | 327,858 | Apache-2.0 | 1 / 0+0 / 1 | `fastmcp`, fastmcp 4.2.12 | 4,376 |
| 7 | `excel-mcp-server` | 2.6.4 | 273,759 | MIT | 46 / 0+0 / 0 | mcp SDK `MCPServer`, mcp 2.4.1 | 41,069 |
| 8 | `awslabs.aws-documentation-mcp-server` | 1.2.8 | 250,685 | Apache-2.0 | 5 / 0+0 / 0 | mcp SDK `MCPServer`, mcp 2.4.1 | 2,951 |
| 9 | `markitdown-mcp` | 0.0.1a9 | 188,280 | MIT | 1 / 0+0 / 0 | mcp SDK `MCPServer`, mcp 2.4.1 | 152 |
| 10 | `chroma-mcp` | 0.2.6 | 188,204 | Apache-2.0 | 13 / 0+0 / 0 | mcp SDK `FastMCP`, mcp 1.6.0 | 674 |
| 11 | `serena-agent` | 2.1.0 | 130,810 | GPL-3.0-or-later | 3 / 0+0 / 0 | mcp SDK `MCPServer`, mcp 2.2.0 | 70,885 |
| 12 | `awslabs.aws-iac-mcp-server` | 1.0.27 | 127,353 | Apache-2.0 | 9 / 0+0 / 0 | `fastmcp`, fastmcp 3.4.18 | 3,186 |
| 13 | `duckduckgo-mcp-server` | 0.8.0 | 115,124 | MIT | 3 / 0+0 / 0 | mcp SDK `MCPServer`, mcp 2.4.1 | 4,478 |
| 14 | `dbt-mcp` | 2.10.4 | 95,691 | Apache-2.0 | 13 / 1+0 / 0 | mcp SDK `FastMCP`, mcp 1.30.0 | 17,237 |
| 15 | `office-word-mcp-server` | 1.1.11 | 83,989 | MIT | 54 / 0+0 / 0 | `fastmcp`, fastmcp 4.2.12 | 7,216 |
| 16 | `office-powerpoint-mcp-server` | 2.0.7 | 73,335 | MIT | 37 / 0+0 / 0 | mcp SDK `FastMCP`, mcp 1.30.0 | 6,179 |
| 17 | `basic-memory` | 1.1.0 | 61,152 | AGPL-3.0-or-later | 16 / 81+3 / 4 | `fastmcp`, fastmcp 4.2.6 | 138,427 |
| 18 | `mcp-brasil` | 0.16.0 | 54,567 | MIT | 7 / 88+0 / 70 | `fastmcp`, fastmcp 4.2.12 | 62,481 |
| 19 | `mcp-server-calculator` | 0.3.0 | 49,852 | MIT | 1 / 0+0 / 0 | mcp SDK `FastMCP`, mcp 1.30.0 | 72 |
| 20 | `jupyter-mcp-server` | 2.3.10 | 43,146 | BSD-3-Clause | 19 / 1+3 / 1 | mcp SDK `MCPServer`, mcp 2.4.1 | 22,298 |

Spares:

| # | package | version | downloads/month | licence | tools / resources / prompts | framework | LOC |
|---|---|---|---:|---|---|---|---:|
| 21 | `mcp-server-motherduck` | 1.1.1 | 39,988 | (file) MIT | 4 / 0+0 / 0 | `fastmcp`, fastmcp 4.2.12 | 1,716 |
| 22 | `pdf-tools-mcp` | 0.1.4 | 30,796 | MIT | 9 / 0+0 / 0 | mcp SDK `FastMCP`, mcp 1.30.0 | 931 |
| 23 | `mcp-server-qdrant` | 0.9.0 | 27,874 | Apache-2.0 | 2 / 0+0 / 0 | `fastmcp`, fastmcp 4.2.12 | 1,357 |
| 24 | `osm-mcp-server` | 0.1.1 | 20,215 | (file) MIT | 12 / 0+2 / 0 | mcp SDK `FastMCP`, mcp 1.30.0 | 1,589 |
| 25 | `fedlex-mcp` | 2.1.0 | 18,526 | MIT | 12 / 1+1 / 0 | mcp SDK `MCPServer`, mcp 2.4.1 | 3,449 |

## Selected: npm (ranked by api.npmjs.org `last-month`, 2026-11-29 to 2026-12-28)

| # | package | version | downloads/month | licence | tools / resources / prompts | framework | LOC |
|---|---|---|---:|---|---|---|---:|
| 1 | `@playwright/mcp` | 0.0.88 | 49,754,909 | Apache-2.0 | 25 / 0+0 / 0 | bundled SDK, sdk 1.32.0 | 445 |
| 2 | `chrome-devtools-mcp` | 1.17.0 | 14,175,314 | BSD-3-Clause | 38 / 0+0 / 0 | `McpServer`, bundled | 37,217 |
| 3 | `@modelcontextprotocol/server-pdf` | 2.2.0 | 8,166,835 | MIT | 9 / 1+0 / 0 | `McpServer`, server 2.3.1 | 12,379 |
| 4 | `@modelcontextprotocol/server-filesystem` | 2.6.0 | 5,595,600 | Apache-2.0 + MIT (MCP relicensing notice) | 18 / 0+1 / 0 | `McpServer`, server 2.6.0 | 5,409 |
| 5 | `@wonderwhy-er/desktop-commander` | 0.3.9 | 5,151,655 | MIT | 25 / 2+0 / 0 | low-level `Server`, sdk 1.32.3 | 42,106 |
| 6 | `@bytebase/dbhub` | 2.9.0 | 3,284,533 | MIT | 2 / 0+0 / 0 | `McpServer`, server 2.6.0 | 36,404 |
| 7 | `@modelcontextprotocol/server-everything` | 2.5.1 | 1,370,027 | Apache-2.0 + MIT (MCP relicensing notice) | 16 / 8+4 / 4 | `McpServer`, server 2.6.0 | 7,007 |
| 8 | `@pandacss/mcp` | 2.8.0 | 1,078,829 | MIT | 12 / 0+0 / 0 | `McpServer`, sdk 1.32.3 | 320 |
| 9 | `next-devtools-mcp` | 0.4.2 | 1,016,285 | MIT | 4 / 0+0 / 0 | low-level `Server`, sdk 1.25.2 | 1,710 |
| 10 | `@modelcontextprotocol/server-memory` | 2.2.4 | 933,319 | Apache-2.0 + MIT (MCP relicensing notice) | 9 / 1+0 / 0 | `McpServer`, server 2.6.0 | 2,122 |
| 11 | `@modelcontextprotocol/server-sequential-thinking` | 2.2.2 | 863,338 | Apache-2.0 + MIT (MCP relicensing notice) | 1 / 0+0 / 0 | `McpServer`, server 2.6.0 | 594 |
| 12 | `@qwen-code/node-repl-mcp` | 0.33.3 | 669,926 | Apache-2.0 | 2 / 0+0 / 0 | `McpServer`, sdk 1.32.3 | 8,381 |
| 13 | `@modelcontextprotocol/server-postgres` | 0.6.2 | 568,841 | MIT | 1 / 1+0 / 0 | low-level `Server`, sdk 1.0.1 | 113 |
| 14 | `@shopify/dev-mcp` | 1.19.8 | 438,755 | ISC | 5 / 0+0 / 1 | `McpServer`, sdk 1.32.2 | 30,301 |
| 15 | `@react-grab/mcp` | 0.1.37 | 352,874 | (file) MIT | 1 / 0+0 / 0 | `McpServer`, sdk 1.32.3 | 65,586 |
| 16 | `@ui5/mcp-server` | 0.3.3 | 285,005 | Apache-2.0 | 10 / 0+0 / 0 | `McpServer`, sdk 1.32.3 | 5,821 |
| 17 | `tlaplus-mcp` | 1.0.3 | 280,562 | MIT | 3 / 3+0 / 2 | `McpServer`, sdk 1.32.3 | 1,147 |
| 18 | `@eslint/mcp` | 0.3.17 | 273,585 | Apache-2.0 | 1 / 0+0 / 0 | `McpServer`, sdk 1.32.3 | 115 |
| 19 | `@letoribo/mcp-graphql-enhanced` | 5.5.1 | 241,918 | MIT | 3 / 1+2 / 1 | `McpServer`, sdk 1.32.3 | 3,602 |
| 20 | `@drawio/mcp` | 1.15.5 | 208,710 | AGPL-3.0-only | 9 / 0+0 / 0 | low-level `Server`, sdk 1.32.3 | 66,777 |

Spares:

| # | package | version | downloads/month | licence | tools / resources / prompts | framework | LOC |
|---|---|---|---:|---|---|---|---:|
| 21 | `n8n-mcp` | 2.109.0 | 202,475 | MIT | 7 / 5+0 / 0 | low-level `Server`, sdk 1.32.2 | 99,055 |
| 22 | `mcp-hello-world` | 1.1.2 | 188,350 | MIT | 3 / 1+1 / 1 | `McpServer`, sdk 1.32.3 | 259 |
| 23 | `@cap-js/mcp-server` | 0.1.0 | 173,382 | Apache-2.0 | 2 / 0+0 / 0 | `McpServer`, sdk 1.32.3 | 1,947 |
| 24 | `@antv/mcp-server-chart` | 0.9.10 | 153,870 | MIT | 27 / 0+0 / 0 | low-level `Server`, sdk 1.32.3 | 2,672 |
| 25 | `@next-ai-drawio/mcp-server` | 0.4.17 | 139,326 | Apache-2.0 | 16 / 0+0 / 1 | `McpServer`, sdk 1.32.3 | 45,105 |

LOC is the server's own code: for PyPI the `.py` lines in the wheel; for npm the TypeScript/JavaScript source in the
cloned repo where one was cloned, otherwise the JavaScript in the tarball (inflated where the package ships a
bundle, e.g. `@react-grab/mcp`, `@shopify/dev-mcp`). `@playwright/mcp` shows only the wrapper repo. The
"resources" column is resources + resource templates.

## Rejected candidates

"verified" means the package was installed and run here; everything else was rejected from its metadata,
description or source without running it.

### PyPI

| package | downloads/month | why not |
|---|---:|---|
| `mcp-for-blender` | 5,065,962 | needs a running Blender with its add-on (external desktop app); GPL |
| `mcp-proxy-for-aws` | 2,178,050 | proxy, not a server |
| `mcp-atlassian` | 1,624,754 | every tool needs Atlassian credentials |
| `fastapi-mcp` | 1,370,594 | framework |
| `databricks-mcp` | 852,312 | helper library; Databricks credentials |
| `mcp-grafana` | 584,511 | launcher for a Go binary; needs Grafana |
| `mcpylib` | 563,115 | not an MCP SDK server (no mcp/fastmcp dependency); non-commercial licence |
| `mcpo` | 545,353 | proxy |
| `mcp-testing` | 498,170 | test framework |
| `mcp-proxy` | 463,622 | proxy |
| `django-mcp-server` | 361,518 | framework |
| `lean-lsp-mcp` | 340,753 | verified: starts (22 tools) and `lean_loogle` works keyless, but 18 tools need a Lean 4 toolchain + lake project (not installed; not staged). First alternate if a Lean toolchain is acceptable as a fixture |
| `awslabs.aws-api-mcp-server` | 339,739 | AWS credentials |
| `blender-mcp` | 305,364 | needs Blender |
| `workspace-mcp` | 286,528 | Google OAuth credentials |
| `mcp-server-appwrite` | 253,980 | Appwrite API key |
| `mcpforunityserver` | 245,071 | needs the Unity editor |
| `deep-agentic-core-mcp` | 231,278 | verified: built on the low-level `mcp.server.Server`, not FastMCP |
| `awslabs.cloudwatch-mcp-server` | 216,386 | AWS credentials |
| `awslabs.aws-pricing-mcp-server` | 192,463 | AWS credentials |
| `logfire-mcp` | 185,800 | Logfire token |
| `pagerduty-mcp` | 160,540 | PagerDuty token |
| `analytics-mcp` | 150,767 | Google credentials |
| `godot-ai` | 148,111 | verified: starts (47 tools) but every tool returns PLUGIN_DISCONNECTED without a running Godot editor |
| `windows-mcp` | 134,172 | Windows only |
| `elevenlabs-mcp` | 134,043 | API key |
| `freecad-mcp` | 129,089 | needs FreeCAD |
| `cli-mcp-server` | 116,989 | verified: low-level `Server`, not FastMCP |
| `serper-mcp-server` | 111,990 | API key |
| `mysql-mcp-server` | 108,406 | low-level `Server`; needs MySQL (not installed) |
| `opensearch-mcp-server-py` | 104,526 | needs an OpenSearch cluster (not installed); not attempted |
| `solidworks-mcp-python` | 100,496 | Windows + SolidWorks |
| `arxiv-mcp-server` | 93,341 | verified: low-level `Server`, not FastMCP |
| `notebooklm-mcp-cli` | 92,142 | Google account |
| `unifi-network-mcp` | 92,070 | needs a UniFi controller |
| `mcp-google-sheets` | 85,422 | Google credentials |
| `reflect-mcp` | 83,622 | PolyForm-Noncommercial licence (not open source) |
| `astro-airflow-mcp` | 75,781 | needs a running Airflow; not attempted |
| `jcodemunch-mcp` | 69,032 | custom dual-use licence (not open source) |
| `oxylabs-mcp` | 63,632 | paid API |
| `meilisearch-mcp` | 61,866 | needs a Meilisearch server (not installed); not attempted |
| `mcp-server` | 57,956 | verified: starts keyless (4 calculator tools) but declares no licence and no repository anywhere: not verifiably open source |
| `falcon-mcp` | 56,008 | CrowdStrike credentials |
| `rhinomcp` | 55,343 | needs Rhino |
| `nextcloud-mcp-server` | 54,606 | needs a Nextcloud server |
| `gflow-cli` | 51,122 | Google account |
| `plane-mcp-server` | 50,686 | Plane API key |
| `kicad-mcp-pro` | 49,023 | verified: starts (25 tools) but needs a KiCad install (`kicad-cli` unavailable) for anything beyond listing; AGPL |
| `autoclip-mcp` | 47,498 | verified: starts (20 tools); core clipping tools need an LLM provider key (no provider available keyless) |
| `reactor-mcp-server` | 43,964 | verified: a host for separately installed extensions; exposes only `list_server_toolsets` on its own (framework) |
| `db-connect-mcp` | 40,219 | verified: works against the local PostgreSQL, but built on the low-level `Server`, not FastMCP |
| `mcp-server-sqlite` | 39,990 | verified: low-level `Server`, not FastMCP |
| `mcp-neo4j-cypher` | 38,292 | needs Neo4j (not installed); not attempted |
| `mcp-email-server` | 37,809 | mail account credentials |
| `zotero-mcp-server` | 37,522 | needs Zotero / Zotero API key |
| `stata-mcp` | 34,930 | needs Stata (paid) |
| `pipecat-ai-context-hub` | 29,577 | verified: low-level `Server` |
| `biomcp-python` | 28,453 | verified: a 29-line launcher for a non-Python binary |
| `mfa-servicenow-mcp` | 24,566 | ServiceNow credentials |
| `awslabs.openapi-mcp-server` | 23,914 | generic OpenAPI-to-MCP proxy; test spec host unreachable from the sandbox |
| `mcp-server-duckdb` | 23,474 | verified: low-level `Server` |
| `mcp-gee-sweet` | 20,845 | verified: exits at startup, "All authentication methods failed" (Google Earth Engine) |
| `docling-mcp` | 19,608 | below the cut; heavy (torch); not attempted |
| `openbb-mcp-server` | 18,479 | below the cut; most data providers need keys; not attempted |
| `camas` | 17,393 | verified: low-level `Server`; task runner |
| `build123d-mcp` | 16,036 | below the cut; not attempted |
| `mcp-memory-service` | 11,588 | below the cut; heavy (torch); not attempted |
| `clio-relay` | 10,306 | needs remote compute sites over SSH |
| `tilt-mcp` | 8,822 | needs Tilt |
| `gms-mcp` | 8,796 | verified: 1 tool without a GameMaker project |

Also verified keyless and FastMCP-based, ranked below the spares (ready to use as further spares; installed under
`upstream/pypi/`):

| package | downloads/month | why not |
|---|---:|---|
| `strands-agents-mcp-server` | 16,392 | 3 tools, public docs search |
| `paper-search-mcp` | 15,976 | 57 tools, public scholarly APIs; needs `mcp<2` |
| `mcpdoc` | 15,723 | 2 tools, llms.txt fetcher; needs `mcp<2` |
| `wikipedia-mcp` | 15,504 | 22 tools, Wikipedia API |
| `awslabs.document-loader-mcp-server` | 15,299 | 3 tools, local documents (must sit under cwd) |
| `gesetze-mcp` | 15,132 | 12 tools, German law API |
| `korean-tax-calc-mcp` | 12,067 | 1 dispatcher tool, pure computation; ClickHouse count (42k) is mostly mirror traffic |
| `mcp-alchemy` | 11,825 | 4 tools, SQLAlchemy on a SQLite file |
| `pdf-mcp` | 10,883 | 13 tools, local PDFs |
| `markdown-vault-mcp` | 5,336 | 53 tools, local Markdown vault |
| `ecfr-mcp` | 2,827 | 13 tools, public eCFR API |

### npm

| package | downloads/month | why not |
|---|---:|---|
| `@storybook/addon-mcp` | 17,552,473 | built on `tmcp`, not the official SDK; runs inside a Storybook dev server |
| `@storybook/mcp` | 12,226,075 | built on `tmcp`; library with no bin |
| `mcp-remote` | 11,183,448 | remote bridge (excluded by rule) |
| `mcp-handler` | 8,631,440 | framework/adapter |
| `agent-device` | 7,479,540 | device-automation CLI; no SDK dependency; needs phones/simulators |
| `@processon/mcp-server-processon-node` | 6,308,821 | ProcessOn API key; no licence declared |
| `@upstash/context7-mcp` | 6,026,674 | verified: starts (2 tools) and answered keyless once, but the anonymous quota was exhausted in 2 of 3 runs from this sandbox ("Monthly quota exceeded. Create a free API key"). Staged in upstream/ and eligible again if a recording can be made |
| `@posthog/mcp` | 4,548,719 | SDK/analytics library |
| `mcp-proxy` | 3,795,275 | proxy |
| `fastmcp` | 2,844,121 | framework |
| `@swmansion/argent` | 2,702,931 | needs macOS + iOS simulator |
| `@notionhq/notion-mcp-server` | 1,801,742 | Notion token |
| `mongodb-mcp-server` | 1,727,775 | needs a MongoDB deployment (none installed; Atlas tools need an account); not attempted |
| `chatcut-desktop-mcp` | 1,722,058 | bridge to a desktop app |
| `@hostinger/mcp` | 1,635,223 | API token |
| `rea-agents` | 1,260,535 | verified: installs; a reverse-engineering CLI with hundreds of commands that front external native tools (Ghidra, adb, Playwright); judged a CLI toolkit rather than a server; not probed |
| `expo-mcp` | 1,232,304 | verified: refuses to start without `--dev-server-url` (needs a running Expo dev server) |
| `@sentry/mcp-server` | 1,043,845 | Sentry token |
| `react-devtools-cdt-mcp` | 985,196 | browser library, not a stdio server |
| `@hypic/retouchpro-mcp` | 940,365 | connector to a desktop app |
| `@azure/mcp` | 864,918 | launcher for a .NET binary; Azure credentials |
| `@perplexity-ai/mcp-server` | 837,587 | API key |
| `@zereight/mcp-gitlab` | 816,635 | GitLab token |
| `@modelcontextprotocol/server-slack` | 806,273 | Slack token |
| `dsh-windows-mcp` | 789,718 | Windows only |
| `@deepseek-ai/dsh-cua-mcp` | 783,301 | desktop computer-use; needs a display |
| `@launchdarkly/mcp-server` | 694,635 | API key |
| `@supabase/mcp-server-supabase` | 689,491 | access token |
| `figma-developer-mcp` | 665,401 | Figma token |
| `@azure-devops/mcp` | 654,314 | Azure DevOps credentials |
| `@hypothesi/tauri-mcp-server` | 620,478 | verified: starts (19 tools) but only `get_setup_instructions`/`list_devices` work without a running Tauri app |
| `agentation-mcp` | 619,554 | PolyForm-Shield licence (not open source) |
| `firecrawl-mcp` | 540,312 | API key |
| `supergateway` | 530,608 | transport gateway |
| `@kubb/mcp` | 529,059 | built on `tmcp` |
| `@netlify/mcp` | 520,377 | Netlify auth |
| `@mastra/mcp-docs-server` | 518,245 | verified: starts keyless (8 tools) but is built on `@mastra/mcp` (Mastra's own MCPServer wrapper), not directly on the SDK classes. Staged; eligible if indirect SDK use is accepted |
| `nx-mcp` | 489,577 | verified: starts, but its only tool outside an Nx workspace (`nx_docs`) failed twice with upstream HTTP 502 |
| `@domscribe/relay` | 460,721 | no licence declared in package.json |
| `@softeria/ms-365-mcp-server` | 453,313 | Microsoft account |
| `@modelcontextprotocol/server-github` | 444,391 | GitHub token |
| `@aikidosec/mcp` | 395,499 | API key |
| `mcp-server-axiom` | 386,690 | API token |
| `@imgly/codesign-mcp` | 377,706 | custom licence |
| `xcodebuildmcp` | 345,539 | macOS + Xcode |
| `@sveltejs/mcp` | 326,732 | built on `tmcp` |
| `mcp-vision-server` | 312,543 | model API key |
| `slack-mcp-server` | 283,373 | Slack token |
| `@hubspot/mcp-server` | 273,456 | HubSpot token |
| `kubernetes-mcp-server` | 258,064 | launcher for a Go binary |
| `@effect/ui-devtools` | 253,542 | devtools package with an MCP mode; no SDK dependency declared; not attempted |
| `netsapiens-mcp` | 246,719 | API credentials |
| `@modelcontextprotocol/server-google-maps` | 238,285 | API key |
| `@hasna/todos` | 235,170 | verified: refuses to start without a credential ("no local fallback") |
| `comfyui-mcp` | 232,088 | needs ComfyUI |
| `@tacticlaunch/mcp-linear` | 231,437 | Linear token |
| `gitnexus` | 230,282 | PolyForm-Noncommercial licence |
| `@metamask/device-mcp` | 223,316 | needs mobile devices |
| `email-mcp-pro` | 221,704 | mail credentials |
| `@transcend-io/mcp` | 221,509 | API key |
| `@paperclipai/mcp-server` | 216,749 | needs a Paperclip instance |

Also verified keyless and SDK-based, ranked below the spares (installed under `upstream/npm/`):

| package | downloads/month | why not |
|---|---:|---|
| `mcp-echo-server` | 111,078 | 1 tool |
| `@bitbonsai/mcpvault` | 99,512 | 18 tools, local Markdown vault |
| `@dangahagan/weather-mcp` | 96,927 | 6 tools, public weather APIs |
| `pptx-viewer-mcp` | 93,882 | 79 tools, local .pptx |
| `@mui/mcp` | 91,002 | 3 tools, public MUI docs |
| `lsp-mcp-server` | 84,457 | 29 tools, needs language servers for real answers |
| `@knip/mcp` | 81,027 | 2 tools |
| `@mantine/mcp-server` | 67,134 | 5 tools |
| `@primer/mcp` | 66,656 | 20 tools |
| `mcp-fetch-server` | 62,696 | 6 tools, HTTP fetch |

## How the candidate lists were built

Network sources tried, in order:

| source | result |
|---|---|
| `https://pypistats.org/api/packages/<name>/recent` | works; used for the PyPI ranking (`data.last_month`) |
| hugovk `top-pypi-packages.min.json` (GitHub raw) | works; top 15,000 only (cut-off about 69k/month), used as a cross-check |
| ClickHouse public PyPI dataset (`https://sql-clickhouse.clickhouse.com/?user=demo`, table `pypi.pypi_downloads_per_day`) | works for exact `project IN (...)` sums; a broad `ILIKE '%mcp%'` scan returned partial sums, so it was used only to harvest names. Counts include mirrors and are recorded as `downloads_other` |
| `https://packages.ecosyste.ms/.../dependent_packages?sort=downloads` | works with a descriptive User-Agent (the default curl UA gets HTTP 429); 600 dependents each of `fastmcp` and `mcp`, 800 of `@modelcontextprotocol/sdk` |
| `https://registry.npmjs.org/-/v1/search` | works; six queries x 5 pages x 250. Its `downloads.monthly` field is stale for some packages (`chrome-local-mcp`: 551,906 in search, 737 from the downloads API), so it was used only to find names |
| `https://api.npmjs.org/downloads/point/last-month/<pkg>` | works; used for the npm ranking |
| `https://api.deps.dev`, `https://pypi.org/pypi/<name>/json`, `registry.npmjs.org/<pkg>/latest` | work; used for metadata |
| libraries.io | needs an API key; not used |
| GitHub code search (`gh api search/code`) | not tried; the sources above were sufficient |

Method: (1) union of names from the sources above (3,526 PyPI names, 5,612 npm names); (2) exact monthly counts for
all of them; (3) walk down the ranking, keeping packages whose main purpose is to be an MCP server; (4) install each
plausible candidate, read which server class its source imports, and probe it; (5) stop at 20 + 5 per ecosystem.

Known gaps: a PyPI server whose name and description never mention MCP would only be found through the ecosyste.ms
dependents list (first 600 per dependency); an npm server missing from the registry search pages, or whose search
count is far below its real count, could have been missed (`@modelcontextprotocol/server-postgres` was 399k in
search and 569k in the API). Libraries and CLIs that merely offer an MCP mode (`markitdown`, `semgrep`, `ddgs`,
`scrapling`, `graphifyy`, ...) were not treated as servers.

## Reproducing

Everything was run from `bindings/ports/manifest/tools/` with the system `python3` (3.13), `uv`, Node 22 and npm.

```sh
UP=/home/user/tower-mcp/bindings/ports/upstream

# PyPI: one venv per server, exact pin
mkdir -p $UP/pypi/<pkg> && cd $UP/pypi/<pkg> && uv venv -q --python 3.13 .venv
flock -s /tmp/tm-cpu.lock uv pip install -q --python .venv/bin/python "<pkg>==<version>"
#   extra arguments used:
#   markitdown-mcp                 --prerelease=allow
#   chroma-mcp                     "pydantic<2.12"
#   office-powerpoint-mcp-server, pdf-tools-mcp, osm-mcp-server      "mcp<2"
#   mcp-clickhouse                 chdb
#   dbt-mcp                        dbt-core dbt-duckdb
#   jupyter-mcp-server             ipykernel

# npm: one directory per server, exact pin, no install scripts
mkdir -p $UP/npm/<dir> && cd $UP/npm/<dir> && echo '{"name":"upstream-stage","private":true}' > package.json
flock -s /tmp/tm-cpu.lock npm install --ignore-scripts --no-audit --no-fund "<pkg>@<version>"
#   <dir> is the package name without "@" and with "/" replaced by "__"
#   next-devtools-mcp also has $UP/npm/next-devtools-mcp/fixture-nextproj: npm install --ignore-scripts next react react-dom

# npm sources (where the published repo has a matching tag or gitHead): $UP/npm/<dir>/source
git clone -q --depth 1 --branch <tag> <repo> $UP/npm/<dir>/source      # refs are in tools/npm_repos.json

# fixtures, services, probe
bash make_fixtures.sh              # writes $UP/_fixtures (files, git repo, sqlite db, vault, dbt/eslint/panda projects)
bash pg_fixture.sh start           # PostgreSQL 16 on 127.0.0.1:8301 (runs as the postgres OS user)
bash jupyter_fixture.sh start      # Jupyter server on 127.0.0.1:8302, token "fixture"
python3 -I build_manifest.py       # probes all 50, rewrites ../servers.json ../spares.json ../probe/*
python3 -I build_manifest.py py-mcp-server-git js-eslint-mcp     # or only some ids
python3 -I build_manifest.py --facts-only   # re-read versions/licences/LOC from the installs, keep saved probes
bash jupyter_fixture.sh stop && bash pg_fixture.sh stop
```

One server by hand:

```sh
python3 -I probe.py /tmp/out.jsonl <cwd> 30 -- <entry.command> <entry.args...>      # with entry.env exported
python3 -I call.py  /tmp/call.jsonl <cwd> 30 '[["tool_name", {"arg": 1}]]' -- <entry.command> <entry.args...>
```

`tools/catalog.py` is the hand-written part (start command, environment, smoke calls, replay notes).
`tools/downloads.json` and `tools/npm_repos.json` are the recorded download counts and source refs.

## Notes for the porting and replay agents

- `keyless_notes` mixes two kinds of statement: what the smoke calls showed (recorded under `probe.smoke`), and
  hints about paths, environment switches and tools that were not called. The hints were checked by grep against
  the staged code where possible, not by running them; treat them as starting points for the recording.
- For PyPI, `source_dir` is the installed package directory inside the venv (wheels ship readable source). Where a
  wheel has several top-level packages it is `site-packages` and `source_top_level` names the ones that belong to
  the server. For npm it is the cloned repo (sub)directory when `source_ref` is set, otherwise the installed package.
- The PostgreSQL and Jupyter fixtures are not left running; start them before probing or recording the three
  servers that need them.
- `entry.env` always redirects `HOME` and the XDG dirs to `upstream/_work/<id>/home`. Several servers write there
  (basic-memory, serena, desktop-commander, chroma's model cache). `build_manifest.py` wipes `_work/<id>` before
  each probe (except the Jupyter one, which holds the running fixture).
- Some servers write into their fixture: `serena-agent` and `code-review-graph` create `.serena/` and
  `.code-review-graph/` in `_fixtures/repo`, `dbt-mcp` writes `target/` and `logs/` into `_fixtures/dbtproj`.
  Re-run `make_fixtures.sh` (or copy the fixture) before a recording.
- Ports in use: 8301 (PostgreSQL), 8302 (Jupyter), 8310 (`@react-grab/mcp` side channel), 8311
  (`@next-ai-drawio/mcp-server`).
- Many npm servers answer `-32601 Method not found` for `resources/list` or `prompts/list`; that is recorded in
  `unsupported_list_methods` and is behaviour the port has to match.
- `chroma-mcp` and `@modelcontextprotocol/server-postgres` negotiate protocol `2024-11-05`; all others answered `2025-06-18` when asked for it.
- First use downloads a model for `chroma-mcp`, `basic-memory` (semantic search), `mcp-server-qdrant`,
  `@cap-js/mcp-server` and `code-review-graph` (embeddings only).
- Telemetry was switched off where a switch exists: `@wonderwhy-er/desktop-commander`, `chrome-devtools-mcp`,
  `@shopify/dev-mcp`, `n8n-mcp`, `dbt-mcp`, `next-devtools-mcp`.
