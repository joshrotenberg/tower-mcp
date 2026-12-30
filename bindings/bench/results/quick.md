# tower-mcp bindings benchmark

Quick pass: 1 run(s) of 5.0 s per HTTP cell (after 1.0 s warm-up), 3000 sequential stdio calls. Cells show the median, with min-max of the runs in brackets.

- Machine: Intel(R) Xeon(R) Processor, 4 cores, 16087 MB, Linux 6.18.44-fc-v5796
- Python 3.13.18, Node v22.24.0, rustc 1.100.1 (20ddd0171 2026-11-25)
- 2026-12-29 23:38:07 UTC, commit 479d47b + uncommitted changes
- Versions: fastmcp: fastmcp 4.2.12, mcp 2.4.1, pydantic 2.14.4, starlette 1.11.2, uvicorn 0.58.0; mcp: mcp 2.4.1, pydantic 2.14.4, starlette 1.11.2, uvicorn 0.58.0; tower: tower-mcp None; node-sdk: @modelcontextprotocol/sdk 1.32.3, express 5.3.0, zod 4.6.7; engine tower-mcp 0.31.1

One server process per stack, default settings, one tool `echo(text) -> str`. The load client (`tm-load`, Rust) and the server share this machine's cores.

## tools/call echo

| Stack | HTTP c=1 req/s | p50 / p99 ms | HTTP c=32 req/s | p50 / p99 ms | stdio req/s | p50 / p99 ms |
|---|---:|---:|---:|---:|---:|---:|
| tower-mcp (Python) | 7,003 | 0.14 / 0.22 | 20,392 | 1.57 / 2.94 | 9,511 | 0.10 / 0.15 |
| FastMCP | 646 | 1.51 / 2.08 | 791 | 38.58 / 101.98 | 910 | 1.08 / 1.41 |
| mcp (official Python SDK, MCPServer) | 840 | 1.15 / 1.73 | 894 | 34.43 / 83.56 | 1,307 | 0.75 / 1.08 |
| tower-mcp (Node) | 9,410 | 0.10 / 0.17 | 23,703 | 1.35 / 2.15 | 5,532 | 0.18 / 0.25 |
| @modelcontextprotocol/sdk (Node) | 4,986 | 0.17 / 0.45 | 6,637 | 4.32 / 10.20 | 16,545 | 0.05 / 0.13 |

## Start-up, memory, size

| Stack | spawn to `initialize` answered, ms | import, ms (bare interpreter) | idle RSS, MB | RSS after load, MB | installed size, MB |
|---|---:|---:|---:|---:|---:|
| tower-mcp (Python) | 20 (20-20) | 15 (13) | 26.2 | 32.5 | 19.1 |
| FastMCP | 754 (748-802) | 730 (13) | 98.3 | 104.9 | 73.3 |
| mcp (official Python SDK, MCPServer) | 487 (475-494) | 605 (13) | 74.1 | 80.8 | 36.8 |
| tower-mcp (Node) | 26 (25-30) | - | 50.5 | 65.1 | - |
| @modelcontextprotocol/sdk (Node) | 177 (175-188) | 155 (18) | 84.6 | 186.5 | 17.7 |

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

