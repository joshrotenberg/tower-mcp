#!/bin/sh
# Builds the runnable port from the installed upstream package and port.patch:
#   bindings/ports/upstream/_work/py-office-powerpoint-mcp-server-port   the port
#   bindings/ports/upstream/_work/py-office-powerpoint-mcp-server-orig   the same files unpatched (for the line count)
set -eu
here=$(cd "$(dirname "$0")" && pwd)
up=$here/../../upstream
sp=$up/pypi/office-powerpoint-mcp-server/.venv/lib/python3.13/site-packages
for kind in orig port; do
    out=$up/_work/py-office-powerpoint-mcp-server-$kind
    mkdir -p "$out"
    for item in ppt_mcp_server.py slide_layout_templates.json tools utils; do
        (cd "$sp" && find "$item" -type f ! -name '*.pyc') | while read -r f; do
            mkdir -p "$out/$(dirname "$f")"
            cp "$sp/$f" "$out/$f"
        done
    done
done
patch -s -d "$up/_work/py-office-powerpoint-mcp-server-port" -p1 < "$here/port.patch"
