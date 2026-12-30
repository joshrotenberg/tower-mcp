#!/bin/sh
# Makes the port runnable: links the upstream install's packages (git-ignored,
# bindings/ports/upstream) and the tower-mcp binding into ./node_modules.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
UP=$HERE/../../upstream/npm/tlaplus-mcp/node_modules
mkdir -p "$HERE/node_modules/@tower-mcp"
for entry in "$UP"/*; do
  # The original's framework is left out, so the port cannot load it.
  [ "$(basename "$entry")" = "@modelcontextprotocol" ] || ln -sfn "$entry" "$HERE/node_modules/$(basename "$entry")"
done
ln -sfn "$HERE/../../../node" "$HERE/node_modules/@tower-mcp/server"
# tla2tools.jar (3 MB, not copied): build/tlaplus.js looks for lib/ upwards from its own directory.
ln -sfn "$UP/tlaplus-mcp/lib" "$HERE/lib"
