"""A stand-in for the AWS Knowledge MCP server (https://knowledge-mcp.global.api.aws), which the
IaC server calls for its search tools and re-serves as `read_iac_documentation_page`.

    python stub.py PORT                      answers from cassette.json only
    KNOWLEDGE_RECORD=https://knowledge-mcp.global.api.aws python stub.py PORT
                                             also forwards what the cassette lacks and saves the answer

The cassette holds real answers of that server, keyed by method and params, so a replay needs no
network and the search results cannot drift between the recording and the replay. Standard library only.
"""

import json
import os
import sys
import threading
import time
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

HERE = os.path.dirname(os.path.abspath(__file__))
CASSETTE = os.path.join(HERE, "cassette.json")
UPSTREAM = os.environ.get("KNOWLEDGE_RECORD")
LOCK = threading.Lock()

try:
    with open(CASSETTE, encoding="utf-8") as fh:
        TAPE = json.load(fh)
except FileNotFoundError:
    TAPE = {}


def key_of(method, params):
    if method == "initialize":
        return "initialize"
    params = {k: v for k, v in (params or {}).items() if k != "_meta"}
    return method + " " + json.dumps(params, sort_keys=True, separators=(",", ":"))


class Upstream:
    session = None

    @classmethod
    def post(cls, body):
        headers = {"Content-Type": "application/json", "Accept": "application/json, text/event-stream"}
        if cls.session:
            headers["Mcp-Session-Id"] = cls.session
        request = urllib.request.Request(UPSTREAM, json.dumps(body).encode(), headers, method="POST")
        with urllib.request.urlopen(request, timeout=60) as response:
            cls.session = response.headers.get("Mcp-Session-Id") or cls.session
            text = response.read().decode("utf-8")
        return json.loads(text) if text.strip() else None

    @classmethod
    def ask(cls, method, params):
        if method != "initialize" and cls.session is None:
            cls.post({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
                "protocolVersion": "2025-06-18", "capabilities": {},
                "clientInfo": {"name": "cassette-recorder", "version": "0"}}})
            cls.post({"jsonrpc": "2.0", "method": "notifications/initialized"})
        body = {"jsonrpc": "2.0", "id": 1, "method": method}
        if params is not None:
            body["params"] = params
        answer = cls.post(body)
        return {k: answer[k] for k in ("result", "error") if k in answer}


def answer(method, params):
    key = key_of(method, params)
    with LOCK:
        if key in TAPE:
            return TAPE[key]
        if not UPSTREAM:
            return {"error": {"code": -32000, "message": "not in the cassette: " + key[:300]}}
        TAPE[key] = Upstream.ask(method, params)
        with open(CASSETTE, "w", encoding="utf-8") as fh:
            json.dump(TAPE, fh, indent=1, sort_keys=True, ensure_ascii=False)
            fh.write("\n")
        return TAPE[key]


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def _send(self, status, body=b"", content_type="application/json"):
        self.send_response(status)
        if body:
            self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Mcp-Session-Id", "cassette")
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        message = json.loads(self.rfile.read(int(self.headers.get("Content-Length") or 0)) or b"{}")
        if "id" not in message:
            return self._send(202)
        reply = {"jsonrpc": "2.0", "id": message["id"], **answer(message.get("method"), message.get("params"))}
        self._send(200, json.dumps(reply, ensure_ascii=False).encode("utf-8"))

    def do_GET(self):
        self._send(405)

    def do_DELETE(self):
        self._send(200)


def exit_with_parent():
    parent = os.getppid()
    while os.getppid() == parent:
        time.sleep(0.5)
    os._exit(0)


if __name__ == "__main__":
    threading.Thread(target=exit_with_parent, daemon=True).start()
    ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
