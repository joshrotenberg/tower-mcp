#!/bin/sh
# Builds the runnable port: a copy of the pinned upstream package with port.patch applied, in the
# git-ignored work directory bindings/ports/upstream/_work/py-code-review-graph-port/.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
UP=$HERE/../../upstream
SRC=$UP/pypi/code-review-graph/.venv/lib/python3.13/site-packages/code_review_graph
OUT=$UP/_work/py-code-review-graph-port
rm -rf "$OUT"
mkdir -p "$OUT"
cp -r "$SRC" "$OUT/code_review_graph"
find "$OUT" -name __pycache__ -prune -exec rm -rf {} +
patch -s -p1 -d "$OUT" < "$HERE/port.patch"
echo "port written to $OUT"
