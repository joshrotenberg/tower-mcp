#!/usr/bin/env bash
# Run the official MCP conformance suite through the Python package.
#
#   ./run.sh                 start conformance/server.py and test it
#   ./run.sh --url URL       test a server that is already running (for
#                            example the Rust examples/conformance-server)
#   ./run.sh --port N        port for the server this script starts (default 3101)
#
# Runs what .github/workflows/conformance.yml runs: `--suite all` for
# 2025-11-25, 2025-06-18 and 2026-07-28 with an empty expected-failures
# baseline, the three SEP-2640 skills scenarios, and the curl checks of the
# stateless job. Prints one line per run and exits non-zero on any failure.
set -u
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../../.." && pwd)"
version="$(sed -n 's/^ *CONFORMANCE_VERSION: *"\(.*\)"/\1/p' "$repo/.github/workflows/conformance.yml")"
port=3101
url=""
python="${PYTHON:-$here/../.venv/bin/python}"
while [ $# -gt 0 ]; do
  case "$1" in
    --url) url="$2"; shift 2 ;;
    --port) port="$2"; shift 2 ;;
    *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
out="${CONFORMANCE_OUT:-$(mktemp -d)}"
mkdir -p "$out"
printf 'server: []\n' > "$out/empty-baseline.yml"

pid=""
cleanup() { [ -n "$pid" ] && kill "$pid" 2>/dev/null; }
trap cleanup EXIT
if [ -z "$url" ]; then
  "$python" "$here/server.py" --port "$port" > "$out/server.log" 2>&1 &
  pid=$!
  url="http://127.0.0.1:$port/mcp"
  for _ in $(seq 1 50); do
    (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null && break
    kill -0 "$pid" 2>/dev/null || { echo "server exited:"; cat "$out/server.log"; exit 1; }
    sleep 0.1
  done
fi

failed=0
summary=""
note() { summary="$summary$1"$'\n'; }
strip() { sed 's/\x1b\[[0-9;]*m//g' "$1"; }

suite() { # <spec-version>
  local log="$out/suite-$1.log"
  (cd "$out" && npx -y "@modelcontextprotocol/conformance@$version" server \
      --url "$url" --suite all --spec-version "$1" \
      --expected-failures "$out/empty-baseline.yml") > "$log" 2>&1
  local code=$?
  local total; total="$(strip "$log" | grep -m1 '^Total:' || echo 'Total: (no summary)')"
  if [ $code -eq 0 ]; then note "PASS  suite $1  $total"; else note "FAIL  suite $1  $total  (exit $code, $log)"; failed=1; fi
}

skills() {
  local scenario
  for scenario in sep-2640-skills-enumeration sep-2640-skills-manifest sep-2640-skills-directory; do
    local log="$out/$scenario.log"
    (cd "$out" && npx -y "@modelcontextprotocol/conformance@$version" server \
        --url "$url" --scenario "$scenario" --force) > "$log" 2>&1
    local code=$?
    local counts; counts="$(strip "$log" | grep -m1 -i 'passed' || true)"
    if [ $code -ne 0 ] || strip "$log" | grep -q '\] SKIPPED'; then
      note "FAIL  $scenario  $counts  ($log)"; failed=1
    else
      note "PASS  $scenario  $counts"
    fi
  done
}

check() { # <name> <command...>
  local name="$1"; shift
  local log="$out/curl-$1.log"
  if "$@" > "$log" 2>&1; then note "PASS  stateless: $name"; else note "FAIL  stateless: $name  ($log)"; failed=1; fi
}

discover() {
  curl -s -X POST "$url" -H "Content-Type: application/json" -H "MCP-Protocol-Version: 2026-07-28" \
    -H "Mcp-Method: server/discover" \
    -d '{"jsonrpc":"2.0","id":1,"method":"server/discover","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}' \
    -D "$out/discover-headers.txt" -o "$out/discover-body.json"
  cat "$out/discover-body.json"
  grep -q '"supportedVersions"' "$out/discover-body.json" &&
    grep -q '"io.modelcontextprotocol/serverInfo"' "$out/discover-body.json" &&
    grep -q '"capabilities"' "$out/discover-body.json" &&
    ! grep -qi "mcp-session-id" "$out/discover-headers.txt"
}

rejects_missing_meta() { # <tool>
  local status
  status=$(curl -s -o "$out/missing-meta-$1.json" -w "%{http_code}" -X POST "$url" \
    -H "Content-Type: application/json" -H "MCP-Protocol-Version: 2026-07-28" \
    -H "Mcp-Method: tools/call" -H "Mcp-Name: $1" \
    -d '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"'"$1"'","arguments":{}}}')
  cat "$out/missing-meta-$1.json"; echo " http=$status"
  [ "$status" = "400" ] && grep -q -- '-32602' "$out/missing-meta-$1.json"
}

per_request_meta() {
  local response
  response=$(curl -s -X POST "$url" -H "Content-Type: application/json" \
    -H "MCP-Protocol-Version: 2026-07-28" -H "Mcp-Method: tools/call" -H "Mcp-Name: test_per_request_meta" \
    -d '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientInfo":{"name":"test-client","version":"1.0"},"io.modelcontextprotocol/clientCapabilities":{}},"name":"test_per_request_meta","arguments":{}}}')
  echo "$response"
  echo "$response" | grep -q '2026-07-28' && echo "$response" | grep -q 'test-client'
}

listen() {
  curl -sN --max-time 2 -X POST "$url" -H "Content-Type: application/json" \
    -H "MCP-Protocol-Version: 2026-07-28" -H "Mcp-Method: subscriptions/listen" -H "Accept: text/event-stream" \
    -d '{"jsonrpc":"2.0","id":5,"method":"subscriptions/listen","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}},"notifications":{"toolsListChanged":true}}}' \
    -D "$out/sse-headers.txt" -o "$out/sse-stream.txt" || true
  cat "$out/sse-headers.txt" "$out/sse-stream.txt"
  grep -qi "content-type: text/event-stream" "$out/sse-headers.txt" &&
    grep -q '"notifications/subscriptions/acknowledged"' "$out/sse-stream.txt" &&
    grep -q '"io.modelcontextprotocol/subscriptionId":5' "$out/sse-stream.txt"
}

listen_legacy() {
  local content_type
  content_type=$(curl -s -o "$out/listen-legacy.json" -w "%{content_type}" --max-time 3 -X POST "$url" \
    -H "Content-Type: application/json" \
    -d '{"jsonrpc":"2.0","id":8,"method":"subscriptions/listen","params":{}}' || true)
  echo "$content_type"; cat "$out/listen-legacy.json"
  echo "$content_type" | grep -vq "text/event-stream" &&
    grep -q '"error"' "$out/listen-legacy.json" && grep -q -- '-32601' "$out/listen-legacy.json"
}

suite 2025-11-25
suite 2025-06-18
suite 2026-07-28
skills
check "server/discover is well-formed and sessionless" discover
check "final request without _meta is rejected" rejects_missing_meta test_simple_text
check "per-request _meta reaches the handler" per_request_meta
check "test_per_request_meta without _meta is rejected" rejects_missing_meta test_per_request_meta
check "subscriptions/listen opens an acknowledged SSE stream" listen
check "subscriptions/listen is MethodNotFound before 2026-07-28" listen_legacy

echo
echo "=== conformance summary ($url, suite $version) ==="
printf '%s' "$summary"
echo "logs: $out"
if [ $failed -ne 0 ]; then echo "RESULT: FAIL"; exit 1; fi
echo "RESULT: PASS"
