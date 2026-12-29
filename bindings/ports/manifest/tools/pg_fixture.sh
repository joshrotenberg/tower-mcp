#!/bin/bash
# Throwaway PostgreSQL 16 for the two postgres servers (py-postgres-mcp, js-modelcontextprotocol-server-postgres).
# usage: pg_fixture.sh start|stop [port]   (default port 8301, trust auth on 127.0.0.1, table t(id,name) with one row)
# Needs the Debian postgresql-16 binaries and the `postgres` OS user (postgres refuses to run as root).
set -euo pipefail
PORT=${2:-8301}; PG=/tmp/tm-ports-pg-$PORT; BIN=/usr/lib/postgresql/16/bin
case "${1:-}" in
start)
  mkdir -p "$PG"; chown postgres "$PG"; cd /tmp
  [ -d "$PG/data" ] || runuser -u postgres -- $BIN/initdb -D "$PG/data" -A trust -U postgres >/dev/null
  runuser -u postgres -- $BIN/pg_ctl -D "$PG/data" -o "-p $PORT -c listen_addresses=127.0.0.1 -c unix_socket_directories=$PG" -l "$PG/log" -w start
  psql -q -h 127.0.0.1 -p "$PORT" -U postgres -c "create table if not exists t(id int primary key, name text); insert into t values (1,'a') on conflict do nothing" ;;
stop)
  cd /tmp; runuser -u postgres -- $BIN/pg_ctl -D "$PG/data" -m fast -w stop; rm -rf "$PG" ;;
*) echo "usage: $0 start|stop [port]"; exit 2 ;;
esac
