#!/bin/sh
# Builds the runnable port in the git-ignored bindings/ports/upstream/_work/js-next-devtools-mcp-port/:
# the published package as installed, the files under changed/ put over its dist/, and a node_modules/
# whose entries are links to the upstream install's own packages plus @tower-mcp/server (bindings/node).
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
UP=$HERE/../../upstream/npm/next-devtools-mcp/node_modules
OUT=$HERE/../../upstream/_work/js-next-devtools-mcp-port
rm -rf "$OUT"
mkdir -p "$OUT/node_modules/@tower-mcp"
cp -r "$UP/next-devtools-mcp/dist" "$UP/next-devtools-mcp/package.json" "$OUT/"
cp -r "$HERE/changed/." "$OUT/dist/"
for entry in "$UP"/* "$UP"/.bin; do
  [ "$(basename "$entry")" = "@tower-mcp" ] || ln -s "$entry" "$OUT/node_modules/$(basename "$entry")"
done
ln -s "$HERE/../../../node" "$OUT/node_modules/@tower-mcp/server"
echo "port written to $OUT"
