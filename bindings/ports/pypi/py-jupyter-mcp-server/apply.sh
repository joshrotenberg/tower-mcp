#!/bin/sh
# Builds the runnable port: the pinned upstream package (jupyter-mcp-server 2.3.10) with port.patch applied.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
ports=$(cd "$here/../.." && pwd)
src=$ports/upstream/pypi/jupyter-mcp-server/.venv/lib/python3.13/site-packages
work=$ports/upstream/_work/py-jupyter-mcp-server-port
rm -rf "$work"
mkdir -p "$work"
cp -R "$src/jupyter_mcp_server" "$work/jupyter_mcp_server"
find "$work" -name __pycache__ -type d -prune -exec rm -rf {} +
(cd "$work" && patch -p1 -s < "$here/port.patch")
echo "$work"
