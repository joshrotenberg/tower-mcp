#!/bin/sh
# Shared by original.json and port.json: starts the server given as arguments with the wall clock
# frozen (frozen_clock.c), so the tools that print today's date answer the same in every run.
set -eu
mkdir -p "$HOME"
cc -shared -fPIC -O1 -o "$TMPDIR/frozen_clock.so" "$(dirname "$0")/frozen_clock.c" -ldl
LD_PRELOAD="$TMPDIR/frozen_clock.so" exec "$@"
