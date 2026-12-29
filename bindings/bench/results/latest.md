# tower-mcp bindings benchmark

Quick pass: 1 run(s) of 5.0 s per HTTP cell (after 1.0 s warm-up), 3000 sequential stdio calls. Cells show the median, with min-max of the runs in brackets.

- Machine: Intel(R) Xeon(R) Processor, 4 cores, 16087 MB, Linux 6.18.44-fc-v5796
- Python 3.13.18, Node v22.24.0, rustc 1.100.1 (20ddd0171 2026-11-25)
- 2026-12-29 23:04:31 UTC, commit feae226 + uncommitted changes
- Versions: fastmcp: fastmcp 4.2.12, mcp 2.4.1, pydantic 2.14.4, starlette 1.11.2, uvicorn 0.58.0; mcp: mcp 2.4.1, pydantic 2.14.4, starlette 1.11.2, uvicorn 0.58.0; tower: tower-mcp None; node-sdk: @modelcontextprotocol/sdk 1.32.3, express 5.3.0, zod 4.6.7; engine tower-mcp 0.31.1

One server process per stack, default settings, one tool `echo(text) -> str`. The load client (`tm-load`, Rust) and the server share this machine's cores.

## tools/call echo

| Stack | HTTP c=1 req/s | p50 / p99 ms | HTTP c=32 req/s | p50 / p99 ms | stdio req/s | p50 / p99 ms |
|---|---:|---:|---:|---:|---:|---:|
| tower-mcp (Python) | 6,721 | 0.14 / 0.24 | 19,909 | 1.60 / 3.12 | 8,243 | 0.12 / 0.21 |
| FastMCP | 610 | 1.59 / 2.26 | 653 | 44.43 / 131.98 | 812 | 1.20 / 1.80 |
| mcp (official Python SDK, MCPServer) | 794 | 1.22 / 1.76 | 886 | 34.67 / 83.81 | 1,146 | 0.85 / 1.31 |
| tower-mcp (Node) | 9,396 | 0.10 / 0.19 | 23,939 | 1.34 / 2.17 | 9,605 | 0.10 / 0.16 |
| @modelcontextprotocol/sdk (Node) | 4,205 | 0.19 / 0.63 | 4,503 | 5.17 / 31.01 | 14,188 | 0.03 / 0.53 |
| tower-mcp native Rust (reference) | 21,306 | 0.03 / 0.13 | 28,723 | 1.05 / 4.64 | 40,678 | 0.02 / 0.05 |

## Start-up, memory, size

| Stack | spawn to `initialize` answered, ms | import, ms (bare interpreter) | idle RSS, MB | RSS after load, MB | installed size, MB |
|---|---:|---:|---:|---:|---:|
| tower-mcp (Python) | 20 (19-21) | 16 (14) | 23.9 | 30.6 | 13.8 |
| FastMCP | 802 (791-2191) | 776 (14) | 98.3 | 104.9 | 73.3 |
| mcp (official Python SDK, MCPServer) | 506 (490-1193) | 597 (13) | 74.1 | 79.5 | 36.8 |
| tower-mcp (Node) | 31 (27-33) | - | 55.6 | 66.3 | - |
| @modelcontextprotocol/sdk (Node) | 186 (185-188) | 156 (18) | 84.7 | 186.3 | 17.7 |
| tower-mcp native Rust (reference) | 6 (4-9) | - | 10.3 | 15.5 | 11.3 |

Spawn to ready is the median of 5 fresh starts, from process spawn until the HTTP port has answered `initialize`. Import is the wall time of a fresh interpreter that imports the package and exits (median of 5); the bare interpreter's own start is in brackets. RSS is `VmRSS` summed over the server's process tree, 1 s after the port opens and before any request, and again after all HTTP runs. Installed size is `du -sb` of the environment's site-packages or node_modules (for the native server, the binary).

## Targets

| Target | Wanted | Measured | Met |
|---|---|---|---|
| tower-mcp (Python) vs FastMCP, HTTP req/s at concurrency 32 | >= 10x | 30.47 | yes |
| tower-mcp (Python) spawn to ready, ms | < 100 | 20.19 | yes |
| tower-mcp (Python) idle RSS, MB | < 35 | 23.9 | yes |

## Is the load client the limit?

CPU used at concurrency 32, in cores, by the server's process tree and by the load client:

| Stack | req/s | server cores | client cores |
|---|---:|---:|---:|
| tower-mcp (Python) | 19,909 | 2.65 | 0.36 |
| FastMCP | 653 | 1.02 | 0.04 |
| mcp (official Python SDK, MCPServer) | 886 | 1.03 | 0.05 |
| tower-mcp (Node) | 23,939 | 2.44 | 0.42 |
| @modelcontextprotocol/sdk (Node) | 4,503 | 1.05 | 0.19 |
| tower-mcp native Rust (reference) | 28,723 | 0.94 | 0.31 |

## Mixed profile

Per worker: one session, one open GET event stream, and a 10-step cycle of 4 `tools/call echo`, 2 `tools/list`, 2 `resources/read`, 1 templated `resources/read`, and 1 `tools/call slow` (3 steps of 2 ms, progress after each). Not a tuning target.

| Stack | c | ops/s | p50 / p99 ms | slow call p50 / p99 ms | errors | GET streams open | progress seen / expected |
|---|---:|---:|---:|---:|---:|---:|---:|
| tower-mcp (Python) | 1 | 1,073 | 0.17 / 8.69 | 6.64 / 12.47 | 0 | 1 of 1 | 1968 / 1608 |
| tower-mcp (Python) | 32 | 15,234 | 1.25 / 10.48 | 8.09 / 15.08 | 0 | 32 of 32 | 27792 / 22860 |
| FastMCP | 1 | 412 | 1.65 / 9.33 | 8.79 / 10.12 | 0 | 1 of 1 | 738 / 618 |
| FastMCP | 32 | 526 | 56.52 / 186.18 | 73.73 / 211.75 | 0 | 32 of 32 | 978 / 786 |
| mcp (official Python SDK, MCPServer) | 1 | 496 | 1.27 / 8.65 | 8.26 / 9.25 | 0 | 1 of 1 | 897 / 741 |
| mcp (official Python SDK, MCPServer) | 32 | 797 | 39.55 / 82.81 | 56.55 / 102.18 | 0 | 32 of 32 | 1428 / 1200 |

