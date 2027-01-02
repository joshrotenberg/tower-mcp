#!/bin/sh
# Produces the runnable port in bindings/ports/upstream/_work/js-ui5-mcp-server-port (git-ignored):
# the published @ui5/mcp-server 0.3.3 package with port.patch applied, next to a node_modules that links
# the upstream install's packages (without the original's framework) and the tower-mcp binding.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
UP=$HERE/../../upstream/npm/ui5__mcp-server/node_modules
WORK=$HERE/../../upstream/_work/js-ui5-mcp-server-port
rm -rf "$WORK"
mkdir -p "$WORK"
# Code is copied; the rest of the package (templates, guidelines) is linked.
for entry in "$UP/@ui5/mcp-server"/*; do
  case "$(basename "$entry")" in
    lib|bin|package.json) cp -R "$entry" "$WORK/" ;;
    *) ln -s "$entry" "$WORK/$(basename "$entry")" ;;
  esac
done
patch -s -p1 -d "$WORK" < "$HERE/port.patch"
mkdir -p "$WORK/node_modules/@tower-mcp"
for entry in "$UP"/*; do
  [ "$(basename "$entry")" = "@modelcontextprotocol" ] || ln -sfn "$entry" "$WORK/node_modules/$(basename "$entry")"
done
ln -sfn "$HERE/../../../node" "$WORK/node_modules/@tower-mcp/server"
