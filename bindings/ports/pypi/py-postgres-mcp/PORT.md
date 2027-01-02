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

Both entries start through `pg_run.py` (standard library only), a determinism shim that gives every run its
OWN throwaway PostgreSQL cluster: `initdb` (locale C, UTF8) into the run's temp directory, `postgres` on a
free port of 127.0.0.1 picked by the kernel (no unix socket; `fsync` and autovacuum off; as root it runs as
the OS user `postgres`), then `pg_setup.sh <port>` builds the database `replay_pg` (schema `shop` with two
tables, an enum, an index, a sequence and a view, and `public.t`), then the server is started with the
cluster's URL in place of `${PG_URL}`, and the cluster is stopped and deleted when the server exits (it is in
the harness's process group and temp directory, so a killed run leaves nothing either). Nothing is shared:
the fixture cluster on 8301 (`pg_fixture.sh`) is no longer used by this port, and it can be recorded or
replayed while any other port runs, the js postgres port included. Needs the PostgreSQL server binaries
(`PG_BIN`, `initdb` on `PATH`, or `/usr/lib/postgresql/*/bin`) and `psql`.
`./apply.sh`, then `port.json` runs
`python -c "from postgres_mcp import main; main()" --access-mode=unrestricted ${PG_URL}`
with the upstream venv's interpreter and the `-port` directory on `PYTHONPATH`; `original.json` runs the
upstream's `postgres-mcp` script with the same arguments.
The original reports the SDK's version (1.30.0); the port reports that of the `mcp` package found installed next to the port (the binding reads the version from the package's `.dist-info` directory name and imports nothing); a server installed without that package passes `version="1.30.0"` to the constructor or sets `TOWER_MCP_SERVER_VERSION`. The SDK is not imported: after
`initialize`, `tools/list` and a call, `sys.modules` of the port holds no `mcp`, `mcp.*` or `fastmcp` module.

## Cases

All 9 tools with hand-written valid calls against `replay_pg`, plus the harness's invalid calls. No rules.

- `list_schemas`, `list_objects`, `get_object_details`, `execute_sql`, `explain_query` and
  `analyze_db_health` answer from the database.
- `analyze_workload_indexes`, `analyze_query_indexes`, `get_top_queries`, and `explain_query` with
  `hypothetical_indexes`, need the extensions `hypopg` and `pg_stat_statements`, which the cluster
  does not have. They are covered by the server's own "extension is not installed" answer only.
- `analyze_db_health` reads live statistics of the cluster. In the shared cluster those depended on who
  else had used it (the recording said `Index cache hit rate: 99.9%`, a later run of the same original
  100.0%; the connection count moved when the js postgres port was replayed at the same time), so the
  original did not pass its own recording. With a cluster per run the statistics start from the same state.
  One figure still differs between runs of the original: the number in `Connections healthy: N total`
  (`health_type` `connection`, `all` and the default), which counts the server's own pool connections.
  The server runs queries concurrently and its psycopg pool (1 to 5 connections) grows whenever a query
  finds no idle connection, so N is 7 or 8 by timing; 40 runs of the original in a row gave 7, the port
  gave 8 in about one run in fifteen. The session is therefore recorded with
  `replay.py record --server-json original.json --out session.jsonl --cases cases.json --runs 120`
  (about 12 minutes), which saw both and marks that number, and nothing else, unstable on those three
  requests (`unstable-in-original` fires only in a replay where the port's number is not the recorded 7).
  The cache hit rates, the index scan count and every other line were equal in all 120 runs and are
  compared exactly. `check-port` keeps this session as long as `original.json` and `cases.json` are
  unchanged; `check-port --rerecord` would record twice only and lose the mark, so record as above.
- The case `analyze_db_health {"health_type": "connection"}`, taken out when the cluster was shared, is back.
- `execute_sql` cases only read; the replay leaves the database as it was.
- `get_object_details` on `shop.orders` prints the table's constraints. PostgreSQL 16 lists every NOT NULL
  column (primary key columns included) under a generated name made of the OIDs of the schema and the table
  (`16397_16415_1_not_null`), and those change each time `pg_setup.sh` rebuilds the database. So the fixture
  declares `shop.orders` without PRIMARY KEY or NOT NULL and states the same rules as named constraints
  (`orders_id_key` UNIQUE, `orders_customer_fk` FOREIGN KEY, four named CHECKs). The answer holds only names
  written in `pg_setup.sh`, and the recording matches after any rebuild, in a shared cluster or a new one (in the per-run cluster the
  OIDs would be the same every time; the named constraints are kept so the answer does not depend on that).
  The price: that answer shows the types UNIQUE, FOREIGN KEY and CHECK but no PRIMARY KEY, and every column
  as `is_nullable: YES`. `shop.customers` keeps its primary key and NOT NULL columns; it is used by the
  queries, not described by `get_object_details`.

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
