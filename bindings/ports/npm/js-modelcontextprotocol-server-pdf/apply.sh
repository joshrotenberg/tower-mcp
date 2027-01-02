#!/bin/sh
# Builds the runnable port in bindings/ports/upstream/_work/js-modelcontextprotocol-server-pdf-port (git-ignored):
# the TypeScript source of @modelcontextprotocol/server-pdf@2.2.0 (examples/pdf-server of the staged ext-apps
# checkout) as server/, with port.patch applied, bundled with bun the way the package's own build script does
# (the binding kept external), plus the viewer page of the published package and node_modules/ made of links
# to the upstream install's packages and @tower-mcp/server linked to bindings/node. Nothing third-party is
# copied into the repository.
set -e
here=$(cd "$(dirname "$0")" && pwd)
up=$here/../../upstream/npm/modelcontextprotocol__server-pdf
src=$up/source/examples/pdf-server
work=$here/../../upstream/_work/js-modelcontextprotocol-server-pdf-port
[ -f "$src/server.ts" ] || { echo "upstream source missing: $src" >&2; exit 1; }
command -v bun >/dev/null || { echo "bun is needed to bundle the TypeScript source" >&2; exit 1; }
rm -rf "$work"
mkdir -p "$work/server" "$work/node_modules/@tower-mcp"
cp -R "$src/." "$work/server/"
rm -rf "$work/server/dist" "$work/server/node_modules"
[ ! -s "$here/port.patch" ] || patch -s -d "$work" -p1 < "$here/port.patch"
ln -s "$up"/node_modules/* "$work/node_modules/"
ln -s "$here/../../../node" "$work/node_modules/@tower-mcp/server"
cd "$work/server"
ext='--external pdfjs-dist --external @tower-mcp/server --external @tower-mcp/server/*'
bun build pdfjs-polyfill.ts --outdir dist --target node >/dev/null
bun build server.ts --outdir dist --target node $ext --external "./pdfjs-polyfill.js" >/dev/null
bun build main.ts --outfile dist/index.js --target node $ext --external "./server.js" --banner "#!/usr/bin/env node" >/dev/null
cp "$up/node_modules/@modelcontextprotocol/server-pdf/dist/mcp-app.html" dist/
echo "port ready in $work"
