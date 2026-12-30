# postgres-mcp on tower-mcp

Origin: PyPI `postgres-mcp` 0.4.0 (https://github.com/crystaldba/postgres-mcp), MIT (`LICENSE` is the
wheel's). Framework of the original: the official SDK's `FastMCP` (mcp 1.30.0).

The upstream package is over 3,000 lines, so the port is `port.patch` plus `apply.sh`. `apply.sh` copies the
package `postgres_mcp` from the upstream venv's site-packages to
`bindings/ports/upstream/_work/py-postgres-mcp-orig` and `-port`, and applies the patch to the second.

Lines changed: +6 -6 (total 12; original 6633 lines, port 6633 lines)

## What changed

Six import lines, in `server.py`, `allowed_hosts.py` and `database_health/database_health.py`: `mcp.types`,
`mcp.server.fastmcp` and `mcp.server.transport_security` are imported from under `tower_mcp.mcp`. Nothing
else: the tools, their `ToolAnnotations`, the access modes and the lifespan are as upstream.

## How it runs

`./pg_setup.sh` builds the database `replay_pg` (schema `shop` with two tables, an enum, an index, a
sequence and a view, and `public.t`) in the shared fixture cluster on 127.0.0.1:8301
(`bindings/ports/manifest/tools/pg_fixture.sh start`). `./apply.sh`, then `port.json` runs
`python -c "from postgres_mcp import main; main()" --access-mode=unrestricted postgresql://postgres@127.0.0.1:8301/replay_pg`
with the upstream venv's interpreter and the `-port` directory on `PYTHONPATH`.
`TOWER_MCP_SERVER_VERSION=1.30.0` states the version the original reports. The SDK is not imported: after
`initialize`, `tools/list` and a call, `sys.modules` of the port holds no `mcp`, `mcp.*` or `fastmcp` module.

## Cases

All 9 tools with hand-written valid calls against `replay_pg`, plus the harness's invalid calls. No rules.

- `list_schemas`, `list_objects`, `get_object_details`, `execute_sql`, `explain_query` and
  `analyze_db_health` answer from the database.
- `analyze_workload_indexes`, `analyze_query_indexes`, `get_top_queries`, and `explain_query` with
  `hypothetical_indexes`, need the extensions `hypopg` and `pg_stat_statements`, which the fixture cluster
  does not have. They are covered by the server's own "extension is not installed" answer only.
- `analyze_db_health` reads live statistics; five answers differ between the two recordings of the original
  and the harness excuses the changing tokens (`unstable-in-original`).
- A case `analyze_db_health {"health_type": "connection"}` was taken out: it counts every connection to the
  cluster, which other users of the shared fixture change (recorded 8, replayed 7). `health_type: all`
  still includes that check.
- `execute_sql` cases only read; the replay leaves the database as it was.
- `get_object_details` prints PostgreSQL's generated constraint names, which contain the OIDs of the schema
  and table (`16397_16415_1_not_null`). `pg_setup.sh` drops and rebuilds the database, so the OIDs change:
  after running it the recording no longer matches (for the original too) and `check-port --rerecord` is needed.

## Needed from the binding

- The import paths under `tower_mcp.mcp`, with `TransportSecuritySettings` and `FastMCP.settings`.
- The tools are annotated `-> list[TextContent | ImageContent | EmbeddedResource]`. mcp 1.30 publishes an
  `outputSchema` for that (`{"result": [...]}` with the content models' `$defs`) and sends the dumped models
  as `structuredContent`. `SDK1Conventions.output` / `.result` now do the same from a literal copy of those
  schemas (`tower_mcp/_mcp_schema.py`), since the port has no pydantic models of the content types.

## Not verified

`--transport sse` and `streamable-http` (the replay is stdio; the mapping of `settings.host`, `.port` and
`transport_security.allowed_hosts` to the engine's HTTP options has a unit test and was not run against a
client). `--access-mode=restricted` was not recorded.
