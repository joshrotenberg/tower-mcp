# tower-mcp bindings benchmark

Full pass: 5 run(s) of 10.0 s per HTTP cell (after 1.0 s warm-up), 3000 sequential stdio calls (the median of 3 such run(s)). Cells show the median, with min-max of the runs in brackets.

- Machine: Intel(R) Xeon(R) Processor, 4 cores, 16087 MB, Linux 6.18.44-fc-v5796
- Python 3.13.18, Node v22.24.0, rustc 1.100.1 (20ddd0171 2026-11-25)
- 2026-12-30 00:42:22 UTC, commit 6e86653 + uncommitted changes; tower-mcp-node measured again at 2026-12-30 01:34:05; tower-mcp-python, fastmcp, tower-mcp-node measured again at 2026-12-30 16:08:32
- Versions: fastmcp: fastmcp 4.2.12, mcp 2.4.1, pydantic 2.14.4, starlette 1.11.2, uvicorn 0.58.0; mcp: mcp 2.4.1, pydantic 2.14.4, starlette 1.11.2, uvicorn 0.58.0; tower: tower-mcp 0.1.0; node-sdk: @modelcontextprotocol/sdk 1.32.3, express 5.3.0, zod 4.6.7; engine tower-mcp 0.31.1

One server process per stack, default settings, one tool `echo(text) -> str`. The load client (`tm-load`, Rust) and the server share this machine's cores.

## tools/call echo

| Stack | HTTP c=1 req/s | p50 / p99 ms | HTTP c=32 req/s | p50 / p99 ms | stdio req/s | p50 / p99 ms |
|---|---:|---:|---:|---:|---:|---:|
| tower-mcp (Python) | 6,880 (6,814-6,926) | 0.14 / 0.20 | 20,141 (19,972-20,204) | 1.59 / 3.02 | 7,818 (7,811-7,829) | 0.12 / 0.17 |
| FastMCP | 674 (669-678) | 1.44 / 1.96 | 812 (788-859) | 36.72 / 101.03 | 973 (961-976) | 1.02 / 1.19 |
| mcp (official Python SDK, MCPServer) | 846 (829-860) | 1.12 / 1.79 | 1,017 (989-1,025) | 30.25 / 73.01 | 1,299 (1,261-1,369) | 0.74 / 1.09 |
| tower-mcp (Node) | 10,307 (10,014-10,470) | 0.09 / 0.15 | 23,001 (22,748-23,056) | 1.39 / 2.19 | 10,364 (10,200-10,435) | 0.09 / 0.16 |
| @modelcontextprotocol/sdk (Node) | 4,696 (4,606-5,026) | 0.18 / 0.45 | 6,572 (6,549-6,617) | 4.41 / 10.04 | 17,333 (17,160-17,396) | 0.05 / 0.13 |
| tower-mcp native Rust (reference) | 15,059 (14,969-15,237) | 0.06 / 0.09 | 29,639 (29,425-30,329) | 1.08 / 1.66 | 10,372 (10,226-12,926) | 0.09 / 0.14 |
| null server (load client's ceiling) | 24,980 (23,894-25,402) | 0.04 / 0.06 | 199,168 (196,247-199,600) | 0.16 / 0.29 | - | - |

## Start-up, memory, size

| Stack | spawn to `initialize` answered, ms | import, ms (bare interpreter) | idle RSS, MB | RSS after load, MB | installed size, MB |
|---|---:|---:|---:|---:|---:|
| tower-mcp (Python) | 19 (18-21) | 14 (13) | 28.3 | 39.0 | 20.6 |
| FastMCP | 733 (725-832) | 709 (13) | 95.6 | 108.7 | 73.7 |
| mcp (official Python SDK, MCPServer) | 466 (461-499) | 553 (12) | 74.2 | 86.0 | 36.8 |
| tower-mcp (Node) | 24 (23-25) | - | 52.4 | 69.6 | - |
| @modelcontextprotocol/sdk (Node) | 173 (171-184) | 147 (19) | 78.5 | 200.2 | 17.7 |
| tower-mcp native Rust (reference) | 5 (5-5) | - | 10.4 | 19.3 | 11.4 |
| null server (load client's ceiling) | 5 (5-6) | - | 10.2 | 11.3 | - |

Spawn to ready is the median of 5 fresh starts, from process spawn until the HTTP port has answered `initialize`. Import is the wall time of a fresh interpreter that imports the package and exits (median of 5); the bare interpreter's own start is in brackets. RSS is `VmRSS` summed over the server's process tree, 1 s after the port opens and before any request, and again after all HTTP runs. Installed size is `du -sb` of the environment's site-packages or node_modules (for the native server, the binary).

## Targets

| Target | Wanted | Measured | Met |
|---|---|---|---|
| tower-mcp (Python) vs FastMCP, HTTP req/s at concurrency 32 | >= 10x | 24.81 | yes |
| tower-mcp (Python) spawn to ready, ms | < 100 | 19.4 | yes |
| tower-mcp (Python) idle RSS, MB | < 35 | 28.3 | yes |

## Is the load client the limit?

The null server answers every POST with a canned reply and does no protocol work, so its row is what the load client and this machine's loopback can carry. CPU used at concurrency 32, in cores, by the server's process tree and by the load client:

| Stack | req/s | server cores | client cores |
|---|---:|---:|---:|
| tower-mcp (Python) | 20,141 | 2.71 | 0.33 |
| FastMCP | 812 | 1.02 | 0.03 |
| mcp (official Python SDK, MCPServer) | 1,017 | 1.0 | 0.04 |
| tower-mcp (Node) | 23,001 | 2.5 | 0.4 |
| @modelcontextprotocol/sdk (Node) | 6,572 | 1.13 | 0.22 |
| tower-mcp native Rust (reference) | 29,639 | 1.84 | 0.51 |
| null server (load client's ceiling) | 199,168 | 1.16 | 1.87 |

## Mixed profile

Per worker: one session, one open GET event stream, and a 10-step cycle of 4 `tools/call echo`, 2 `tools/list`, 2 `resources/read`, 1 templated `resources/read`, and 1 `tools/call slow` (3 steps of 2 ms, progress after each). Not a tuning target.

| Stack | c | ops/s | p50 / p99 ms | slow call p50 / p99 ms | errors | GET streams open | progress seen / expected |
|---|---:|---:|---:|---:|---:|---:|---:|
| tower-mcp (Python) | 1 | 209 (208-211) | 0.17 / 46.43 | 46.15 / 50.31 | 0 | 1 of 1 | 699 / 633 |
| tower-mcp (Python) | 32 | 6,504 (6,392-6,511) | 0.29 / 49.65 | 45.73 / 50.31 | 0 | 32 of 32 | 21381 / 19533 |
| FastMCP | 1 | 451 (450-453) | 1.51 / 8.69 | 8.21 / 9.20 | 0 | 1 of 1 | 1491 / 1353 |
| FastMCP | 32 | 618 (607-621) | 49.25 / 129.51 | 65.70 / 145.49 | 0 | 32 of 32 | 2052 / 1854 |
| mcp (official Python SDK, MCPServer) | 1 | 541 (536-544) | 1.16 / 8.10 | 7.83 / 8.70 | 0 | 1 of 1 | 1770 / 1608 |
| mcp (official Python SDK, MCPServer) | 32 | 844 (790-847) | 37.26 / 82.90 | 57.25 / 119.14 | 0 | 32 of 32 | 2619 / 2370 |

