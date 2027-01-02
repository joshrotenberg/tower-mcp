#!/bin/sh
# Builds the runnable port: a copy of the pinned upstream package with port.patch applied, in the
# git-ignored work directory bindings/ports/upstream/_work/py-mcp-brasil-port/.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
UP=$HERE/../../upstream
SRC=$UP/pypi/mcp-brasil/.venv/lib/python3.13/site-packages/mcp_brasil
OUT=$UP/_work/py-mcp-brasil-port
rm -rf "$OUT"
mkdir -p "$OUT"
cp -r "$SRC" "$OUT/mcp_brasil"
find "$OUT" -name __pycache__ -prune -exec rm -rf {} +
patch -s -p1 -d "$OUT" < "$HERE/port.patch"
echo "port written to $OUT"
