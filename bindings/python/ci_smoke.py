"""Smoke test for a freshly installed wheel: serve the echo tool over stdio and HTTP, call it once each.

Run with the interpreter the wheel was installed into: `python ci_smoke.py`.
"""
import json
import os
import subprocess
import sys
import tempfile
import time
import urllib.request

SERVER = """
import sys
from tower_mcp import Server
server = Server("smoke")

@server.tool
def echo(text: str) -> str:
    return text

@server.tool
async def aecho(text: str) -> str:
    return text

server.run(transport=sys.argv[1], port=int(sys.argv[2]))
"""

INIT = {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
    "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "smoke", "version": "1"}}}
READY = {"jsonrpc": "2.0", "method": "notifications/initialized"}


def call(i, tool):
    return {"jsonrpc": "2.0", "id": i, "method": "tools/call",
            "params": {"name": tool, "arguments": {"text": "hello"}}}


def check(reply, what):
    text = reply["result"]["content"][0]["text"]
    assert text == "hello", (what, reply)
    print("ok", what)


def stdio(path):
    proc = subprocess.Popen([sys.executable, path, "stdio", "0"], stdin=subprocess.PIPE,
                            stdout=subprocess.PIPE, text=True)
    def send(message, wait=True):
        proc.stdin.write(json.dumps(message) + "\n")
        proc.stdin.flush()
        return json.loads(proc.stdout.readline()) if wait else None
    assert send(INIT)["result"]["serverInfo"]["name"] == "smoke"
    send(READY, wait=False)
    check(send(call(2, "echo")), "stdio sync")
    check(send(call(3, "aecho")), "stdio async")
    proc.stdin.close()
    assert proc.wait(timeout=10) == 0, "stdio server did not exit cleanly when stdin closed"


def http(path, port=18765):
    proc = subprocess.Popen([sys.executable, path, "http", str(port)])
    try:
        url = f"http://127.0.0.1:{port}/mcp"
        headers = {"Content-Type": "application/json", "Accept": "application/json, text/event-stream"}

        def post(message):
            request = urllib.request.Request(url, json.dumps(message).encode(), headers)
            with urllib.request.urlopen(request, timeout=10) as response:
                session = response.headers.get("mcp-session-id")
                if session:
                    headers["Mcp-Session-Id"] = session
                body = response.read().decode()
            if not body:
                return None
            if body.lstrip().startswith("{"):
                return json.loads(body)
            data = [line[5:].strip() for line in body.splitlines() if line.startswith("data:")]
            return json.loads(data[-1])

        for _ in range(100):
            try:
                post(INIT)
                break
            except OSError:
                time.sleep(0.1)
        else:
            raise AssertionError("HTTP server did not come up")
        post(READY)
        check(post(call(2, "echo")), "http sync")
        check(post(call(3, "aecho")), "http async")
    finally:
        proc.terminate()
        proc.wait(timeout=10)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        path = os.path.join(tmp, "server.py")
        with open(path, "w") as f:
            f.write(SERVER)
        stdio(path)
        http(path)
    print("smoke test passed")
