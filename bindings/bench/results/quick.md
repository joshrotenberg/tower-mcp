# tower-mcp bindings benchmark

Quick pass: 1 run(s) of 5.0 s per HTTP cell (after 1.0 s warm-up), 3000 sequential stdio calls (the median of 1 such run(s)). Cells show the median, with min-max of the runs in brackets.

- Machine: Intel(R) Xeon(R) Processor, 4 cores, 16087 MB, Linux 6.18.44-fc-v5796
- Python 3.13.18, Node v22.24.0, rustc 1.100.1 (20ddd0171 2026-11-25)
- 2026-12-29 23:38:07 UTC, commit 479d47b + uncommitted changes; null measured again at 2026-12-30 01:36:22
- Versions: fastmcp: fastmcp 4.2.12, mcp 2.4.1, pydantic 2.14.4, starlette 1.11.2, uvicorn 0.58.0; mcp: mcp 2.4.1, pydantic 2.14.4, starlette 1.11.2, uvicorn 0.58.0; tower: tower-mcp 0.1.0; node-sdk: @modelcontextprotocol/sdk 1.32.3, express 5.3.0, zod 4.6.7; engine tower-mcp 0.31.1

One server process per stack, default settings, one tool `echo(text) -> str`. The load client (`tm-load`, Rust) and the server share this machine's cores.

## tools/call echo

| Stack | HTTP c=1 req/s | p50 / p99 ms | HTTP c=32 req/s | p50 / p99 ms | stdio req/s | p50 / p99 ms |
|---|---:|---:|---:|---:|---:|---:|
| tower-mcp (Python) | 7,003 | 0.14 / 0.22 | 20,392 | 1.57 / 2.94 | 9,511 | 0.10 / 0.15 |
| FastMCP | 646 | 1.51 / 2.08 | 791 | 38.58 / 101.98 | 910 | 1.08 / 1.41 |
| mcp (official Python SDK, MCPServer) | 840 | 1.15 / 1.73 | 894 | 34.43 / 83.56 | 1,307 | 0.75 / 1.08 |
| tower-mcp (Node) | 9,410 | 0.10 / 0.17 | 23,703 | 1.35 / 2.15 | 5,532 | 0.18 / 0.25 |
| @modelcontextprotocol/sdk (Node) | 4,986 | 0.17 / 0.45 | 6,637 | 4.32 / 10.20 | 16,545 | 0.05 / 0.13 |
| tower-mcp native Rust (reference) | 14,649 | 0.06 / 0.11 | 29,790 | 1.08 / 1.71 | 10,384 | 0.09 / 0.14 |
| null server (load client's ceiling) | 24,339 | 0.04 / 0.06 | 197,356 | 0.16 / 0.31 | - | - |

## Start-up, memory, size

| Stack | spawn to `initialize` answered, ms | import, ms (bare interpreter) | idle RSS, MB | RSS after load, MB | installed size, MB |
|---|---:|---:|---:|---:|---:|
| tower-mcp (Python) | 20 (20-20) | 15 (13) | 26.2 | 32.5 | 19.1 |
| FastMCP | 754 (748-802) | 730 (13) | 98.3 | 104.9 | 73.3 |
| mcp (official Python SDK, MCPServer) | 487 (475-494) | 605 (13) | 74.1 | 80.8 | 36.8 |
| tower-mcp (Node) | 26 (25-30) | - | 50.5 | 65.1 | - |
| @modelcontextprotocol/sdk (Node) | 177 (175-188) | 155 (18) | 84.6 | 186.5 | 17.7 |
| tower-mcp native Rust (reference) | 5 (5-5) | - | 10.4 | 15.4 | 11.4 |
| null server (load client's ceiling) | 5 (5-6) | - | 10.1 | 10.7 | - |

Spawn to ready is the median of 5 fresh starts, from process spawn until the HTTP port has answered `initialize`. Import is the wall time of a fresh interpreter that imports the package and exits (median of 5); the bare interpreter's own start is in brackets. RSS is `VmRSS` summed over the server's process tree, 1 s after the port opens and before any request, and again after all HTTP runs. Installed size is `du -sb` of the environment's site-packages or node_modules (for the native server, the binary).

## Targets

| Target | Wanted | Measured | Met |
|---|---|---|---|
| tower-mcp (Python) vs FastMCP, HTTP req/s at concurrency 32 | >= 10x | 25.77 | yes |
| tower-mcp (Python) spawn to ready, ms | < 100 | 20.29 | yes |
| tower-mcp (Python) idle RSS, MB | < 35 | 26.2 | yes |

## Is the load client the limit?

The null server answers every POST with a canned reply and does no protocol work, so its row is what the load client and this machine's loopback can carry. CPU used at concurrency 32, in cores, by the server's process tree and by the load client:

| Stack | req/s | server cores | client cores |
|---|---:|---:|---:|
| tower-mcp (Python) | 20,392 | 2.68 | 0.34 |
| FastMCP | 791 | 1.03 | 0.03 |
| mcp (official Python SDK, MCPServer) | 894 | 1.03 | 0.04 |
| tower-mcp (Node) | 23,703 | 2.44 | 0.41 |
| @modelcontextprotocol/sdk (Node) | 6,637 | 1.2 | 0.23 |
| tower-mcp native Rust (reference) | 29,790 | 1.8 | 0.52 |
| null server (load client's ceiling) | 197,356 | 1.18 | 1.87 |

## Mixed profile

Per worker: one session, one open GET event stream, and a 10-step cycle of 4 `tools/call echo`, 2 `tools/list`, 2 `resources/read`, 1 templated `resources/read`, and 1 `tools/call slow` (3 steps of 2 ms, progress after each). Not a tuning target.

| Stack | c | ops/s | p50 / p99 ms | slow call p50 / p99 ms | errors | GET streams open | progress seen / expected |
|---|---:|---:|---:|---:|---:|---:|---:|
| tower-mcp (Python) | 1 | 1,270 | 0.14 / 6.57 | 6.46 / 6.72 | 0 | 1 of 1 | 2235 / 1905 |
| tower-mcp (Python) | 32 | 19,356 | 0.98 / 9.14 | 7.84 / 11.48 | 0 | 32 of 32 | 34977 / 29028 |
| FastMCP | 1 | 456 | 1.50 / 8.62 | 8.19 / 8.93 | 0 | 1 of 1 | 807 / 684 |
| FastMCP | 32 | 583 | 51.98 / 134.38 | 69.39 / 152.62 | 0 | 32 of 32 | 1056 / 876 |
| mcp (official Python SDK, MCPServer) | 1 | 552 | 1.12 / 8.07 | 7.69 / 8.41 | 0 | 1 of 1 | 996 / 828 |
| mcp (official Python SDK, MCPServer) | 32 | 809 | 38.60 / 86.42 | 55.36 / 103.95 | 0 | 32 of 32 | 1476 / 1218 |

