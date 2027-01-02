#!/bin/sh
# Builds the runnable port from the installed upstream package and port.patch:
#   bindings/ports/upstream/_work/py-postgres-mcp-port/postgres_mcp   the port
#   bindings/ports/upstream/_work/py-postgres-mcp-orig/postgres_mcp   the same files unpatched (for the line count)
set -eu
here=$(cd "$(dirname "$0")" && pwd)
up=$here/../../upstream
sp=$up/pypi/postgres-mcp/.venv/lib/python3.13/site-packages
for kind in orig port; do
    out=$up/_work/py-postgres-mcp-$kind
    mkdir -p "$out"
    (cd "$sp" && find postgres_mcp -type f ! -name '*.pyc') | while read -r f; do
        mkdir -p "$out/$(dirname "$f")"
        cp "$sp/$f" "$out/$f"
    done
done
patch -s -d "$up/_work/py-postgres-mcp-port" -p1 < "$here/port.patch"
