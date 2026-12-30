#!/bin/sh
# Builds the runnable port: the pinned upstream package (serena-agent 2.1.0) with port.patch applied.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
ports=$(cd "$here/../.." && pwd)
src=$ports/upstream/pypi/serena-agent/.venv/lib/python3.13/site-packages
work=$ports/upstream/_work/py-serena-agent-port
rm -rf "$work"
mkdir -p "$work"
cp -R "$src/serena" "$work/serena"
find "$work" -name __pycache__ -type d -prune -exec rm -rf {} +
(cd "$work" && patch -p1 -s < "$here/port.patch")
echo "$work"
