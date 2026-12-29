# tower-mcp bindings benchmark

Full pass: 5 run(s) of 10.0 s per HTTP cell (after 1.0 s warm-up), 3000 sequential stdio calls. Cells show the median, with min-max of the runs in brackets.

- Machine: Intel(R) Xeon(R) Processor, 4 cores, 16087 MB, Linux 6.18.44-fc-v5796
- Python 3.10.20, Node v22.24.0, rustc 1.100.1 (20ddd0171 2026-11-25)
- 2026-12-29 23:16:36 UTC, commit feae226 + uncommitted changes
- Versions: fastmcp: fastmcp 4.2.12, mcp 2.4.1, pydantic 2.14.4, starlette 1.11.2, uvicorn 0.58.0; mcp: mcp 2.4.1, pydantic 2.14.4, starlette 1.11.2, uvicorn 0.58.0; tower: tower-mcp None; node-sdk: @modelcontextprotocol/sdk 1.32.3, express 5.3.0, zod 4.6.7; engine tower-mcp 0.31.1

One server process per stack, default settings, one tool `echo(text) -> str`. The load client (`tm-load`, Rust) and the server share this machine's cores.

## tools/call echo

| Stack | HTTP c=1 req/s | p50 / p99 ms | HTTP c=32 req/s | p50 / p99 ms | stdio req/s | p50 / p99 ms |
|---|---:|---:|---:|---:|---:|---:|
| tower-mcp (Python) | 10,752 (9,804-11,045) | 0.09 / 0.15 | 23,036 (22,413-23,936) | 1.38 / 2.27 | 14,191 | 0.07 / 0.14 |
| FastMCP | 649 (644-655) | 1.49 / 2.14 | 728 (691-769) | 40.39 / 120.34 | 902 | 1.08 / 1.44 |
| mcp (official Python SDK, MCPServer) | 853 (846-861) | 1.12 / 1.69 | 977 (963-981) | 31.66 / 82.93 | 1,357 | 0.73 / 0.97 |

## Start-up, memory, size

| Stack | spawn to `initialize` answered, ms | import, ms (bare interpreter) | idle RSS, MB | RSS after load, MB | installed size, MB |
|---|---:|---:|---:|---:|---:|
| tower-mcp (Python) | 16 (16-18) | 13 (12) | 24.4 | 34.8 | 13.9 |
| FastMCP | 765 (755-774) | 780 (14) | 98.4 | 111.4 | 73.3 |
| mcp (official Python SDK, MCPServer) | 482 (480-482) | 586 (14) | 74.2 | 86.1 | 36.8 |

Spawn to ready is the median of 5 fresh starts, from process spawn until the HTTP port has answered `initialize`. Import is the wall time of a fresh interpreter that imports the package and exits (median of 5); the bare interpreter's own start is in brackets. RSS is `VmRSS` summed over the server's process tree, 1 s after the port opens and before any request, and again after all HTTP runs. Installed size is `du -sb` of the environment's site-packages or node_modules (for the native server, the binary).

## Targets

| Target | Wanted | Measured | Met |
|---|---|---|---|
| tower-mcp (Python) vs FastMCP, HTTP req/s at concurrency 32 | >= 10x | 31.63 | yes |
| tower-mcp (Python) spawn to ready, ms | < 100 | 15.99 | yes |
| tower-mcp (Python) idle RSS, MB | < 35 | 24.4 | yes |

## Is the load client the limit?

The null server answers every POST with a canned reply and does no protocol work, so its row is what the load client and this machine's loopback can carry. CPU used at concurrency 32, in cores, by the server's process tree and by the load client:

| Stack | req/s | server cores | client cores |
|---|---:|---:|---:|
| tower-mcp (Python) | 23,036 | 2.26 | 0.38 |
| FastMCP | 728 | 1.02 | 0.03 |
| mcp (official Python SDK, MCPServer) | 977 | 1.02 | 0.04 |

