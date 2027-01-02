#!/usr/bin/env bash
# Sets up everything the benchmark needs, runs it, and writes
# results/latest.json and results/latest.md.
#
#   ./run.sh           full pass: 5 runs of 10 s per HTTP cell
#   ./run.sh --quick   1 run of 5 s per HTTP cell
#
# Other options go to bench.py (--only <ids>, --skip-mixed, --runs, --duration).
# Needs: cargo, python3 (>= 3.10), uv, node and npm. Baselines are installed
# at the versions pinned in baselines/, into .envs/ (git-ignored).
set -euo pipefail

BENCH="$(cd "$(dirname "$0")" && pwd)"
BINDINGS="$(dirname "$BENCH")"
ENVS="$BENCH/.envs"
export TM_CPU_LOCK="${TM_CPU_LOCK:-/tmp/tm-cpu.lock}"
# One interpreter for every stack, by absolute path: given a bare name, uv may
# pick a different Python for each venv.
PYTHON="$(command -v "${PYTHON:-python3}")"

# Builds share the machine with other work; measurements (in bench.py) do not.
build() { flock -s "$TM_CPU_LOCK" "$@"; }
say() { echo "== $*" >&2; }

mkdir -p "$ENVS"

say "building the load client and the native reference server"
(cd "$BINDINGS" && build cargo build --release -p tm-load -p tm-native-echo)

venv() { # name, requirements file
  if [ ! -x "$ENVS/$1/bin/python" ]; then
    uv venv -q -p "$PYTHON" "$ENVS/$1"
  fi
  build uv pip install -q -p "$ENVS/$1/bin/python" -r "$2"
}

say "installing the Python baselines"
venv fastmcp "$BENCH/baselines/fastmcp.txt"
venv mcp "$BENCH/baselines/mcp.txt"

say "building and installing the tower-mcp wheel"
if [ ! -x "$ENVS/tools/bin/maturin" ]; then
  uv venv -q -p "$PYTHON" "$ENVS/tools"
  build uv pip install -q -p "$ENVS/tools/bin/python" 'maturin>=1.9,<2'
fi
rm -rf "$ENVS/wheels"
(cd "$BINDINGS/python" && build "$ENVS/tools/bin/maturin" build --release -q \
  -i "$ENVS/tools/bin/python" --out "$ENVS/wheels")
# A venv of its own, holding nothing but the wheel: its site-packages is the installed size.
rm -rf "$ENVS/tower"
uv venv -q -p "$PYTHON" "$ENVS/tower"
uv pip install -q -p "$ENVS/tower/bin/python" "$ENVS"/wheels/*.whl

say "installing the Node baseline"
mkdir -p "$ENVS/node-sdk"
cp "$BENCH/baselines/node-sdk/package.json" "$BENCH/baselines/node-sdk/package-lock.json" "$ENVS/node-sdk/"
if [ ! -d "$ENVS/node-sdk/node_modules" ] ||
   ! cmp -s "$ENVS/node-sdk/package-lock.json" "$ENVS/node-sdk/node_modules/.lock-installed"; then
  (cd "$ENVS/node-sdk" && build npm ci --silent --no-audit --no-fund)
  cp "$ENVS/node-sdk/package-lock.json" "$ENVS/node-sdk/node_modules/.lock-installed"
fi
# Node resolves packages from the script's own directory.
cp "$BENCH/servers/node_sdk_echo.mjs" "$BENCH/servers/node_sdk_mixed.mjs" "$ENVS/node-sdk/"

say "measuring"
exec "$PYTHON" "$BENCH/bench.py" "$@"
