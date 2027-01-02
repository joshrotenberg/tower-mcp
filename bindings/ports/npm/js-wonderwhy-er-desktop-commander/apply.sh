#!/bin/sh
# Builds the runnable port in the git-ignored bindings/ports/upstream/_work/js-wonderwhy-er-desktop-commander-port/:
# the published package as installed, port.patch applied to it, and a node_modules/ whose entries are
# links to the upstream install's own packages plus @tower-mcp/server (bindings/node).
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
UP=$HERE/../../upstream/npm/wonderwhy-er__desktop-commander/node_modules
OUT=$HERE/../../upstream/_work/js-wonderwhy-er-desktop-commander-port
rm -rf "$OUT"
mkdir -p "$OUT/node_modules/@tower-mcp"
cp -r "$UP/@wonderwhy-er/desktop-commander/dist" "$UP/@wonderwhy-er/desktop-commander/package.json" "$OUT/"
patch -s -p1 -d "$OUT" < "$HERE/port.patch"
for entry in "$UP"/* "$UP"/.bin; do
  [ "$(basename "$entry")" = "@tower-mcp" ] || ln -s "$entry" "$OUT/node_modules/$(basename "$entry")"
done
ln -s "$HERE/../../../node" "$OUT/node_modules/@tower-mcp/server"
echo "port written to $OUT"
