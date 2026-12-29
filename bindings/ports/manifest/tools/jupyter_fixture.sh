#!/bin/bash
# Local Jupyter server for py-jupyter-mcp-server. usage: jupyter_fixture.sh start|stop [port]  (default 8302, token "fixture")
set -euo pipefail
PORT=${2:-8302}; HERE=$(cd "$(dirname "$0")" && pwd); UP=$HERE/../../upstream
ROOT=$UP/_work/py-jupyter-mcp-server/jupyter-root; PIDF=$UP/_work/py-jupyter-mcp-server/jupyter-$PORT.pid
case "${1:-}" in
start)
  mkdir -p "$ROOT" "$UP/_work/py-jupyter-mcp-server/home"; cd "$ROOT"
  HOME=$UP/_work/py-jupyter-mcp-server/home nohup "$UP/pypi/jupyter-mcp-server/.venv/bin/python" -m jupyter_server \
    --allow-root --no-browser --ip 127.0.0.1 --port "$PORT" --ServerApp.port_retries=0 \
    --IdentityProvider.token=fixture > ../jupyter-$PORT.log 2>&1 &
  echo $! > "$PIDF"
  for _ in $(seq 40); do curl -sf -m 2 "http://127.0.0.1:$PORT/api/status?token=fixture" >/dev/null && { echo "jupyter up on $PORT (pid $(cat "$PIDF"))"; exit 0; }; sleep 0.5; done
  echo "jupyter did not come up; see $ROOT/../jupyter-$PORT.log" >&2; exit 1 ;;
stop) kill "$(cat "$PIDF")" && rm -f "$PIDF" ;;
*) echo "usage: $0 start|stop [port]"; exit 2 ;;
esac
