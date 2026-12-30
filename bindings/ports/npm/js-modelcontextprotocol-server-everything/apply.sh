#!/bin/sh
# Builds the runnable port in bindings/ports/upstream/_work/js-modelcontextprotocol-server-everything-port (git-ignored):
# the files of the published @modelcontextprotocol/server-everything@2.5.1 (dist/ as server/, package.json), with port.patch
# applied, and node_modules/ made of links to the upstream install's packages plus @tower-mcp/server
# linked to bindings/node. Nothing third-party is copied into the repository.
set -e
here=$(cd "$(dirname "$0")" && pwd)
up=$here/../../upstream/npm/modelcontextprotocol__server-everything/node_modules
pkg=$up/@modelcontextprotocol/server-everything
work=$here/../../upstream/_work/js-modelcontextprotocol-server-everything-port
[ -d "$pkg/dist" ] || { echo "upstream install missing: $pkg" >&2; exit 1; }
rm -rf "$work"
mkdir -p "$work/server" "$work/node_modules/@tower-mcp"
cp -R "$pkg/dist/." "$work/server/"
cp "$pkg/package.json" "$work/"
[ ! -s "$here/port.patch" ] || patch -s -d "$work" -p1 < "$here/port.patch"
ln -s "$up"/* "$work/node_modules/"
ln -s "$here/../../../node" "$work/node_modules/@tower-mcp/server"
echo "port ready in $work"
