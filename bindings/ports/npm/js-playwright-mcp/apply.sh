#!/bin/sh
# Builds the runnable port in the git-ignored work directory
# bindings/ports/upstream/_work/js-playwright-mcp-port/: a node_modules tree that links every
# package of the upstream install, except playwright-core, which holds the server (a copy with
# port.patch applied), @playwright/mcp (an unchanged copy, so that its cli.js loads that playwright-core)
# and @tower-mcp/server (a copy of the files bindings/node publishes plus this machine's addon,
# kept current by manifest/tools/sync_node_binding.mjs).
# @modelcontextprotocol/* is left out, so the port cannot load the SDK.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
UP=$HERE/../../upstream
NM=$UP/npm/playwright__mcp/node_modules
PKG=playwright-core
CLI=@playwright/mcp
OUT=$UP/_work/js-playwright-mcp-port
rm -rf "$OUT"
mkdir -p "$OUT/node_modules"
for entry in "$NM"/* "$NM"/@*/*; do
  rel=${entry#"$NM"/}
  case $rel in "$PKG" | "$CLI" | @tower-mcp/* | @modelcontextprotocol/* | '*' | '@*/*') continue ;; @*/*) ;; @*) mkdir -p "$OUT/node_modules/$rel"; continue ;; esac
  ln -s "$entry" "$OUT/node_modules/$rel"
done
cp -r "$NM/$PKG" "$OUT/node_modules/$PKG"
cp -r "$NM/$CLI" "$OUT/node_modules/$CLI"
patch -s -p1 -d "$OUT/node_modules/$PKG" < "$HERE/port.patch"
# The copy of the binding; port.json runs the same command before every start ("prepare"), so the
# copy cannot fall behind bindings/node.
node "$HERE/../../manifest/tools/sync_node_binding.mjs" "$OUT/node_modules/@tower-mcp/server"
echo "port written to $OUT"
