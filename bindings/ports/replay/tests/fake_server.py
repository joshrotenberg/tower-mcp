"""A tiny MCP server on the standard library only, for the harness's own tests.

    python fake_server.py [--http PORT]

FAKE_VARIANT (comma separated) alters behaviour so the tests can exercise each rule:
  cosmetic   schema spelled differently, JSON text spaced differently, extra capabilities,
             other validation wording, other cursors
  desc       a tool description changes
  text       a result text changes
  success    the failing tool succeeds
  rpcerror   invalid arguments answered with a JSON-RPC error instead of isError
  notool     one tool is not registered
  noprogress progress notifications are not sent
  wordy      the tool's own error text changes
  full       also advertises resources (with subscribe), prompts and completions, and serves them
  stale      (with full) completion values change
"""

import json
import os
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

VARIANT = set(filter(None, os.environ.get("FAKE_VARIANT", "").split(",")))
COSMETIC = "cosmetic" in VARIANT
FULL = "full" in VARIANT


def tools():
    if COSMETIC:
        add_schema = {
            "$schema": "https://json-schema.org/draft/2020-12/schema", "title": "addArguments", "type": "object",
            "properties": {"a": {"title": "A", "type": "integer"}, "b": {"$ref": "#/$defs/Int"}},
            "required": ["b", "a"], "additionalProperties": False, "$defs": {"Int": {"type": "integer", "title": "Int"}},
        }
        label = {"anyOf": [{"type": "null"}, {"type": "string"}], "default": None, "title": "Label"}
    else:
        add_schema = {"type": "object", "properties": {"a": {"type": "integer"}, "b": {"type": "integer"}},
                      "required": ["a", "b"]}
        label = {"type": ["string", "null"], "default": None}
    out = [
        {"name": "add", "description": "Add two integers." if "desc" not in VARIANT else "Adds.",
         "inputSchema": add_schema},
        {"name": "info", "description": "Describe the fixture.",
         "inputSchema": {"type": "object", "properties": {"label": label}}},
        {"name": "fail", "description": "Always fails.",
         "inputSchema": {"type": "object", "properties": {"reason": {"type": "string"}}, "required": ["reason"]}},
        {"name": "count", "description": "Count with progress.",
         "inputSchema": {"type": "object", "properties": {"n": {"type": "integer", "minimum": 2, "maximum": 3}},
                         "required": ["n"]}},
    ]
    return [t for t in out if not ("notool" in VARIANT and t["name"] == "info")]


def text(value, error=False):
    result = {"content": [{"type": "text", "text": value}]}
    if error:
        result["isError"] = True
    return result


class Invalid(Exception):
    pass


def check(schema, args):
    if not isinstance(args, dict):
        raise Invalid("arguments must be an object")
    for name in schema.get("required", []):
        if name not in args:
            raise Invalid(f"{name}: field required" if not COSMETIC else f"missing property '{name}'")
    for name, value in args.items():
        kind = schema.get("properties", {}).get(name, {}).get("type")
        if kind == "integer" and (not isinstance(value, int) or isinstance(value, bool)) or \
                kind == "string" and not isinstance(value, str):
            raise Invalid(f"{name}: not a valid {kind}" if not COSMETIC else f"'{name}' must be {kind}")


def handle(msg, send):
    method, params, rid = msg.get("method"), msg.get("params") or {}, msg.get("id")

    def reply(result=None, error=None):
        if rid is not None:
            send({"jsonrpc": "2.0", "id": rid, **({"error": error} if error else {"result": result})})

    if method == "initialize":
        caps = {"tools": {"listChanged": False}}
        if FULL:
            caps.update(resources={"subscribe": True}, prompts={}, completions={})
        if COSMETIC:
            caps = {"tools": {"listChanged": True}, "logging": {}, "resources": {"subscribe": True}}
        info = {"name": "fake", "version": "1.0"}
        if COSMETIC:
            info["title"] = "Fake"
        reply({"protocolVersion": params.get("protocolVersion"), "capabilities": caps, "serverInfo": info,
               "instructions": "A fake."})
    elif method == "ping":
        reply({})
    elif method == "tools/list":
        listed = tools()
        cursor = params.get("cursor")
        second = "page-two" if not COSMETIC else "cGFnZTI="
        if cursor is None:
            reply({"tools": listed[:2], "nextCursor": second})
        elif cursor == second:
            reply({"tools": listed[2:]})
        else:
            reply(error={"code": -32602, "message": "bad cursor"})
    elif FULL and method == "resources/list":
        reply({"resources": [{"uri": "mem://a", "name": "a"}]})
    elif FULL and method == "resources/templates/list":
        reply({"resourceTemplates": [{"uriTemplate": "mem://{key}", "name": "by key"}]})
    elif FULL and method == "prompts/list":
        reply({"prompts": [{"name": "ask", "arguments": [{"name": "topic", "required": True}]}]})
    elif FULL and method in ("resources/subscribe", "resources/unsubscribe"):
        reply({})
    elif FULL and method == "completion/complete":
        values = ["alpha", "beta"] if "stale" not in VARIANT else ["alpha"]
        reply({"completion": {"values": values, "hasMore": False}})
    elif method in ("resources/list", "resources/templates/list"):
        if COSMETIC:
            reply({"resources" if method == "resources/list" else "resourceTemplates": []})
        else:
            reply(error={"code": -32601, "message": "Method not found"})
    elif method == "prompts/list":
        reply({"prompts": []})
    elif method == "tools/call":
        name, args = params.get("name"), params.get("arguments")
        tool = next((t for t in tools() if t["name"] == name), None)
        if tool is None:
            return reply(text(f"Unknown tool: {name}", True))
        schema = [t for t in tools() if t["name"] == name][0]["inputSchema"]
        schema = {"type": "object", "properties": {"a": {"type": "integer"}, "b": {"type": "integer"}},
                  "required": ["a", "b"]} if name == "add" else schema
        try:
            check(schema, args)
        except Invalid as exc:
            if "rpcerror" in VARIANT:
                return reply(error={"code": -32602, "message": str(exc)})
            return reply(text(f"validation failed: {exc}", True))
        if name == "add":
            total = args["a"] + args["b"] + (1 if "text" in VARIANT else 0)
            reply({**text(str(total)), "structuredContent": {"result": total}})
        elif name == "info":
            data = {"fixture": os.environ.get("REPLAY_FIXTURE"), "files": sorted(os.listdir(os.environ["REPLAY_FIXTURE"])),
                    "pid": os.getpid(), "at": time.time_ns(), "unit": "ns" if "text" not in VARIANT else "s"}
            reply(text(json.dumps(data, indent=2) if COSMETIC else json.dumps(data, sort_keys=True)))
        elif name == "fail":
            if "success" in VARIANT:
                reply(text(f"boom: {args['reason']}"))
            else:
                reply(text(f"boom: {args['reason']}" if "wordy" not in VARIANT else f"kaboom: {args['reason']}", True))
        elif name == "count":
            token = (params.get("_meta") or {}).get("progressToken")
            if "noprogress" not in VARIANT:
                for i in range(1, args["n"] + 1):
                    send({"jsonrpc": "2.0", "method": "notifications/progress",
                          "params": {"progressToken": token, "progress": i, "total": args["n"]}})
            reply(text(f"counted to {args['n']}"))
    elif method == "resources/read":
        reply(error={"code": -32002, "message": f"Resource not found: {params.get('uri')}"})
    elif method == "prompts/get":
        reply(error={"code": -32602, "message": f"Unknown prompt: {params.get('name')}"})
    elif rid is not None:
        reply(error={"code": -32601, "message": f"Method not found: {method}"})


def stdio():
    def send(obj):
        sys.stdout.write(json.dumps(obj) + "\n")
        sys.stdout.flush()
    for line in sys.stdin:
        if line.strip():
            handle(json.loads(line), send)


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def do_DELETE(self):
        self.send_response(200)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def do_POST(self):
        msg = json.loads(self.rfile.read(int(self.headers.get("Content-Length", 0))))
        if "id" not in msg:
            self.send_response(202)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        out = []
        handle(msg, out.append)
        if msg.get("method") == "ping":  # plain JSON for one method, SSE for the rest: both paths get used
            body = json.dumps(out[-1]).encode()
            ctype = "application/json"
        else:
            body = "".join(f"event: message\ndata: {json.dumps(o)}\n\n" for o in out).encode()
            ctype = "text/event-stream"
        self.send_response(200)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Mcp-Session-Id", "fake-session")
        self.end_headers()
        self.wfile.write(body)


if __name__ == "__main__":
    if len(sys.argv) > 2 and sys.argv[1] == "--http":
        ThreadingHTTPServer(("127.0.0.1", int(sys.argv[2])), Handler).serve_forever()
    else:
        stdio()
