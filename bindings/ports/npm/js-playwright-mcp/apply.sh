#!/bin/sh
# Builds the runnable port in the git-ignored work directory
# bindings/ports/upstream/_work/js-playwright-mcp-port/: a node_modules tree that links every
# package of the upstream install, except playwright-core, which holds the server (a copy with
# port.patch applied), @playwright/mcp (an unchanged copy, so that its cli.js loads that playwright-core)
# and @tower-mcp/server (a copy of the files bindings/node publishes plus this machine's addon).
# @modelcontextprotocol/* is left out, so the port cannot load the SDK.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
UP=$HERE/../../upstream
NM=$UP/npm/playwright__mcp/node_modules
PKG=playwright-core
CLI=@playwright/mcp
BINDING=$HERE/../../../node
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
mkdir -p "$OUT/node_modules/@tower-mcp/server"
(cd "$BINDING" && node -p 'require("./package.json").files.join("\n")' | while read -r f; do cp "$f" "$OUT/node_modules/@tower-mcp/server/"; done
 cp package.json tower-mcp.*.node "$OUT/node_modules/@tower-mcp/server/")
echo "port written to $OUT"
