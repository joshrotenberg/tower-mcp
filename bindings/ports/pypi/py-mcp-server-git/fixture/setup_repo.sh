#!/bin/sh
# Builds the repository the recording works on, then runs the server given as arguments.
# Fixed identity and dates, so every hash is the same in each run of the original and of the port.
set -e
R="$REPLAY_FIXTURE/repo"
export GIT_AUTHOR_NAME=fixture GIT_AUTHOR_EMAIL=fixture@example.invalid
export GIT_COMMITTER_NAME=fixture GIT_COMMITTER_EMAIL=fixture@example.invalid
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
commit() { GIT_AUTHOR_DATE="$1" GIT_COMMITTER_DATE="$1" git commit -q -m "$2"; }
mkdir -p "$R" && cd "$R"
git init -q -b main
printf 'hello\n' > a.txt
printf 'def add(a, b):\n    return a + b\n' > calc.py
git add . && commit 2026-01-01T00:00:00Z init
printf 'def sub(a, b):\n    return a - b\n' >> calc.py
git add . && commit 2026-01-02T00:00:00Z 'add sub'
git checkout -q -b feature
printf '# Notes\n\nfeature work\n' > notes.md
git add . && commit 2026-01-03T00:00:00Z 'notes on feature'
git checkout -q main
printf 'world\n' >> a.txt
git add . && commit 2026-01-04T00:00:00Z 'extend a.txt'
git tag v1
git remote add origin https://example.invalid/fixture.git
# Left for the status and diff tools: one staged change, one unstaged change, one untracked file.
printf 'staged line\n' > staged.txt && git add staged.txt
# calc.py is the same on main and on feature, so a checkout carries this change along.
printf '# unstaged line\n' >> calc.py
printf 'untracked\n' > untracked.txt
cd "$REPLAY_FIXTURE"
# New commits made through the server get a fixed date too.
export GIT_AUTHOR_DATE=2026-02-01T00:00:00Z GIT_COMMITTER_DATE=2026-02-01T00:00:00Z
exec "$@"
