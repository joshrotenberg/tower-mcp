#!/bin/sh
# Builds the runnable port: the installed upstream package (mcp-server-fetch 2026.12.25, from its
# venv under bindings/ports/upstream/) with port.patch applied, in the git-ignored work directory
# that port.json runs. Run it again after changing port.patch.
set -e
here=$(cd "$(dirname "$0")" && pwd)
up="$here/../../upstream"
pkg=mcp_server_fetch
src="$up/pypi/mcp-server-fetch/.venv/lib/python3.13/site-packages/$pkg"
out="$up/_work/py-mcp-server-fetch-port"
rm -rf "$out" && mkdir -p "$out"
cp -r "$src" "$out/$pkg"
find "$out" -name __pycache__ -prune -exec rm -rf {} +
(cd "$out" && patch -s -p1 < "$here/port.patch")
echo "port written to $out/$pkg"
