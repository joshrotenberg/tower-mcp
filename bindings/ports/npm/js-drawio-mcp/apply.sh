#!/bin/sh
# Builds the runnable port in the git-ignored bindings/ports/upstream/_work/js-drawio-mcp-port/:
# the published package as installed (AGPL-3.0-only, not copied into this repository), port.patch
# applied to it, and a node_modules/ whose entries are links to the upstream install's own packages
# plus @tower-mcp/server (bindings/node).
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
UP=$HERE/../../upstream/npm/drawio__mcp/node_modules
OUT=$HERE/../../upstream/_work/js-drawio-mcp-port
rm -rf "$OUT"
mkdir -p "$OUT/node_modules/@tower-mcp"
cp -r "$UP/@drawio/mcp/src" "$UP/@drawio/mcp/vendor" "$UP/@drawio/mcp/package.json" "$UP/@drawio/mcp/LICENSE" "$OUT/"
patch -s -p1 -d "$OUT" < "$HERE/port.patch"
for entry in "$UP"/* "$UP"/.bin; do
  [ "$(basename "$entry")" = "@tower-mcp" ] || ln -s "$entry" "$OUT/node_modules/$(basename "$entry")"
done
ln -s "$HERE/../../../node" "$OUT/node_modules/@tower-mcp/server"
echo "port written to $OUT"
