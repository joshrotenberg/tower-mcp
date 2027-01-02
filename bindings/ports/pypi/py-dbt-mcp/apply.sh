#!/bin/sh
# Builds the runnable port from the installed upstream package and port.patch:
#   bindings/ports/upstream/_work/py-dbt-mcp-port/dbt_mcp   the port
#   bindings/ports/upstream/_work/py-dbt-mcp-orig/dbt_mcp   the same files unpatched (for the line count)
set -eu
here=$(cd "$(dirname "$0")" && pwd)
up=$here/../../upstream
sp=$up/pypi/dbt-mcp/.venv/lib/python3.13/site-packages
for kind in orig port; do
    out=$up/_work/py-dbt-mcp-$kind
    mkdir -p "$out"
    (cd "$sp" && find dbt_mcp -type f ! -name '*.pyc') | while read -r f; do
        mkdir -p "$out/$(dirname "$f")"
        cp "$sp/$f" "$out/$f"
    done
done
patch -s -d "$up/_work/py-dbt-mcp-port" -p1 < "$here/port.patch"
