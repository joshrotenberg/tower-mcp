#!/bin/sh
# Makes the runnable port: the pinned upstream package, copied out of its venv, with port.patch applied.
# usage: apply.sh [output directory]   (default: ../../upstream/_work/py-awslabs-aws-iac-mcp-server-port, which must not exist yet)
set -eu
here=$(cd "$(dirname "$0")" && pwd)
src="$here/../../upstream/pypi/awslabs.aws-iac-mcp-server/.venv/lib/python3.13/site-packages"
out="${1:-$here/../../upstream/_work/py-awslabs-aws-iac-mcp-server-port}"
if [ -e "$out" ]; then
    echo "$out exists already: move it away first" >&2
    exit 1
fi
mkdir -p "$out"
tar -C "$src" --exclude=__pycache__ -cf - awslabs | tar -C "$out" -xf -
patch -s -p1 -d "$out" < "$here/port.patch"
echo "port written to $out"
