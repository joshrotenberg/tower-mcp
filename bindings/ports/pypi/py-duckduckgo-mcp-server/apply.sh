#!/bin/sh
# Builds the runnable port: the installed upstream package (duckduckgo-mcp-server 0.8.0, from its
# venv under bindings/ports/upstream/) with port.patch applied, in the git-ignored work directory
# that port.json runs. Run it again after changing port.patch.
set -e
here=$(cd "$(dirname "$0")" && pwd)
up="$here/../../upstream"
pkg=duckduckgo_mcp_server
src="$up/pypi/duckduckgo-mcp-server/.venv/lib/python3.13/site-packages/$pkg"
out="$up/_work/py-duckduckgo-mcp-server-port"
rm -rf "$out" && mkdir -p "$out"
cp -r "$src" "$out/$pkg"
find "$out" -name __pycache__ -prune -exec rm -rf {} +
(cd "$out" && patch -s -p1 < "$here/port.patch")
echo "port written to $out/$pkg"
