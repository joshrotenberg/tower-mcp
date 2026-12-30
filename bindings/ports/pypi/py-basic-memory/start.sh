#!/bin/sh
# Shared by original.json and port.json: starts the server given as arguments with the wall clock
# and the file times of fake_clock.c, so dates and time stamps are the same in every run.
set -eu
mkdir -p "$HOME"
cc -shared -fPIC -O1 -o "$TMPDIR/fake_clock.so" "$(dirname "$0")/fake_clock.c" -ldl
LD_PRELOAD="$TMPDIR/fake_clock.so" exec "$@"
