#!/bin/sh
# Builds the runnable port: the pinned upstream package with this directory's changed files laid over it.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
ports=$(cd "$here/../.." && pwd)
src=$ports/upstream/pypi/awslabs.aws-documentation-mcp-server/.venv/lib/python3.13/site-packages/awslabs
work=$ports/upstream/_work/py-awslabs-aws-documentation-mcp-server-port
rm -rf "$work"
mkdir -p "$work"
cp -R "$src" "$work/awslabs"
find "$work" -name __pycache__ -type d -prune -exec rm -rf {} +
cp -R "$here/awslabs/." "$work/awslabs/"
echo "$work"
