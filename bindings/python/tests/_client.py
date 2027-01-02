"""A minimal MCP client for the tests: standard library only."""

import http.client
import json
import threading
import time

CAPS = {"sampling": {}, "elicitation": {}, "roots": {}}


class Client:
    """Streamable HTTP. ``version`` 2025-11-25 opens a session; 2026-07-28 is
    stateless and sends the per-request ``_meta`` block instead."""

    def __init__(self, port, version="2025-11-25", capabilities=CAPS, path="/mcp"):
        self.port, self.version, self.capabilities, self.path = port, version, capabilities, path
        self.session = None
        self.notifications = []
        self.headers = {}
        self.on_request = None  # fn(method, params) -> result
        self._id = 0
        self.init = None
        if version != "2026-07-28":
            self.init = self.request("initialize", {
                "protocolVersion": version, "capabilities": capabilities,
                "clientInfo": {"name": "tests", "version": "1"}})
            self._post({"jsonrpc": "2.0", "method": "notifications/initialized"})

    def _post(self, body, extra=None):
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
        headers = {"Content-Type": "application/json", "Accept": "application/json, text/event-stream"}
        if self.session:
            headers["Mcp-Session-Id"] = self.session
        if self.version == "2026-07-28" or self.session:
            headers["MCP-Protocol-Version"] = self.version
        headers.update(extra or {})
        conn.request("POST", self.path, json.dumps(body), headers)
        response = conn.getresponse()
        self.headers = dict(response.getheaders())
        self.session = response.getheader("Mcp-Session-Id") or self.session
        return conn, response

    def listen(self):
        """Open the session's GET stream (2025 sessions): notifications that
        belong to no response arrive there."""
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
        conn.request("GET", self.path, headers={
            "Accept": "text/event-stream", "Mcp-Session-Id": self.session,
            "MCP-Protocol-Version": self.version})
        response = conn.getresponse()
        assert response.status == 200, response.status

        def pump():
            try:
                for line in response:
                    if line.startswith(b"data:"):
                        message = json.loads(line[5:])
                        if "method" in message and "id" not in message:
                            self.notifications.append(message)
            except Exception:
                pass

        threading.Thread(target=pump, daemon=True).start()
        self._stream = conn
        return self

    def wait_for(self, method, timeout=3.0):
        """The first notification with this method, waiting for it if needed."""
        deadline = time.monotonic() + timeout
        while True:
            for message in list(self.notifications):
                if message["method"] == method:
                    return message
            if time.monotonic() > deadline:
                raise AssertionError(f"no {method} among {self.notifications}")
            time.sleep(0.01)

    def raw(self, method, params=None, *, meta=None):
        """One request; returns the whole JSON-RPC response object."""
        self._id += 1
        request_id = self._id
        params = dict(params or {})
        extra = {}
        if self.version == "2026-07-28":
            params["_meta"] = {
                "io.modelcontextprotocol/protocolVersion": self.version,
                "io.modelcontextprotocol/clientCapabilities": self.capabilities,
                "io.modelcontextprotocol/clientInfo": {"name": "tests", "version": "1"},
                **(meta or {})}
            extra["Mcp-Method"] = method
            if "name" in params or "uri" in params:
                extra["Mcp-Name"] = params.get("name") or params["uri"]
        elif meta:
            params["_meta"] = meta
        conn, response = self._post(
            {"jsonrpc": "2.0", "id": request_id, "method": method, "params": params}, extra)
        try:
            if "text/event-stream" not in (response.getheader("Content-Type") or ""):
                return json.loads(response.read() or b"null")
            for line in response:
                if not line.startswith(b"data:"):
                    continue
                message = json.loads(line[5:])
                if "method" in message and "id" in message:
                    result = self.on_request(message["method"], message.get("params"))
                    self._post({"jsonrpc": "2.0", "id": message["id"], "result": result})[0].close()
                elif "method" in message:
                    self.notifications.append(message)
                elif message.get("id") == request_id:
                    return message
            raise AssertionError("the stream ended without a response")
        finally:
            conn.close()

    def request(self, method, params=None, **kw):
        response = self.raw(method, params, **kw)
        if "error" in response:
            raise RpcError(response["error"])
        return response["result"]

    def call(self, name, arguments=None, **kw):
        return self.request("tools/call", {"name": name, "arguments": arguments or {}, **kw.pop("params", {})}, **kw)

    def text(self, name, arguments=None, **kw):
        result = self.call(name, arguments, **kw)
        assert not result.get("isError"), result
        return result["content"][0]["text"]


class RpcError(Exception):
    def __init__(self, error):
        super().__init__(error.get("message"))
        self.code, self.message, self.data = error.get("code"), error.get("message"), error.get("data")
