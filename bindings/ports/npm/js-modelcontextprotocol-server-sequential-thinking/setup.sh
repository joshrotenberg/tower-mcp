#!/bin/sh
# Makes ./node_modules for the port: links to the upstream install's packages (nothing is copied)
# plus @tower-mcp/server linked to bindings/node. Run once before check-port.
set -e
here=$(cd "$(dirname "$0")" && pwd)
up=$here/../../upstream/npm/modelcontextprotocol__server-sequential-thinking/node_modules
[ -d "$up" ] || { echo "upstream install missing: $up" >&2; exit 1; }
rm -rf "$here/node_modules"
mkdir -p "$here/node_modules/@tower-mcp"
ln -s "$up"/* "$here/node_modules/"
ln -s "$here/../../../node" "$here/node_modules/@tower-mcp/server"
