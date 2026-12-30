#!/bin/sh
# Makes the port runnable: a git-ignored node_modules/ next to the port whose entries are links to the
# upstream install's own packages, plus @tower-mcp/server linked to bindings/node. Nothing is copied.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
UP=$HERE/../../upstream/npm/modelcontextprotocol__server-postgres/node_modules
rm -rf "$HERE/node_modules"
mkdir -p "$HERE/node_modules/@tower-mcp"
for entry in "$UP"/* "$UP"/.bin; do
  [ "$(basename "$entry")" = "@tower-mcp" ] || ln -s "$entry" "$HERE/node_modules/$(basename "$entry")"
done
ln -s "$HERE/../../../node" "$HERE/node_modules/@tower-mcp/server"
