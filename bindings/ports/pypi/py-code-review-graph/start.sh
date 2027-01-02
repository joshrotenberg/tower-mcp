#!/bin/sh
# Shared by original.json and port.json: turns the fixture copy into a git repository with two
# commits (fixed identity and dates, so the hashes are the same in every run), then starts the server
# given as arguments inside it with the wall clock frozen (frozen_clock.c). A .git directory cannot
# be committed as a fixture.
set -eu
cd "$REPLAY_FIXTURE/repo"
export GIT_AUTHOR_DATE='2026-01-01T00:00:00Z' GIT_COMMITTER_DATE='2026-01-01T00:00:00Z'
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
g() { git -c user.name=fixture -c user.email=fixture@example.invalid "$@"; }
git init -q -b main
g add . && g commit -qm "initial shop package"
cp ../change/cart.py shop/cart.py
export GIT_AUTHOR_DATE='2026-01-02T00:00:00Z' GIT_COMMITTER_DATE='2026-01-02T00:00:00Z'
g add . && g commit -qm "cart: validate price, remove_item"
unset GIT_AUTHOR_DATE GIT_COMMITTER_DATE
mkdir -p "$HOME"
cc -shared -fPIC -O1 -o "$TMPDIR/frozen_clock.so" "$(dirname "$0")/frozen_clock.c" -ldl
LD_PRELOAD="$TMPDIR/frozen_clock.so" exec "$@"
