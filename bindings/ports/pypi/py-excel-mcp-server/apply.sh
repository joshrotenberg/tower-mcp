#!/bin/sh
# Builds the runnable port: the pinned upstream package (excel-mcp-server 2.6.4) with port.patch applied.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
ports=$(cd "$here/../.." && pwd)
src=$ports/upstream/pypi/excel-mcp-server/.venv/lib/python3.13/site-packages
work=$ports/upstream/_work/py-excel-mcp-server-port
rm -rf "$work"
mkdir -p "$work"
cp -R "$src/excel_mcp" "$work/excel_mcp"
find "$work" -name __pycache__ -type d -prune -exec rm -rf {} +
(cd "$work" && patch -p1 -s < "$here/port.patch")
echo "$work"
