#!/bin/sh
# Produces the runnable port in bindings/ports/upstream/_work/js-letoribo-mcp-graphql-enhanced-port (git-ignored):
# the published @letoribo/mcp-graphql-enhanced 5.5.1 package with port.patch applied, next to a node_modules that links
# the upstream install's packages (without the original's framework) and the tower-mcp binding.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
UP=$HERE/../../upstream/npm/letoribo__mcp-graphql-enhanced/node_modules
WORK=$HERE/../../upstream/_work/js-letoribo-mcp-graphql-enhanced-port
rm -rf "$WORK"
mkdir -p "$WORK"
# Code is copied; the rest of the package is linked.
for entry in "$UP/@letoribo/mcp-graphql-enhanced"/*; do
  case "$(basename "$entry")" in
    dist|package.json) cp -R "$entry" "$WORK/" ;;
    *) ln -s "$entry" "$WORK/$(basename "$entry")" ;;
  esac
done
patch -s -p1 -d "$WORK" < "$HERE/port.patch"
mkdir -p "$WORK/node_modules/@tower-mcp"
for entry in "$UP"/*; do
  [ "$(basename "$entry")" = "@modelcontextprotocol" ] || ln -sfn "$entry" "$WORK/node_modules/$(basename "$entry")"
done
ln -sfn "$HERE/../../../node" "$WORK/node_modules/@tower-mcp/server"
