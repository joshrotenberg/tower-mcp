"""A small MCP client over streamable HTTP, for servers that call or re-serve
the tools of a remote server (`fastmcp.Client`, `ProxyClient`, `Tool.from_tool`).

It knows `initialize`, `tools/list` and `tools/call`, uses only the standard
library, and is imported only by a server that asks for it. Each
`async with` block is one session with the remote server.
"""

from ..._frameworks import TextContent, ToolError, _View

__all__ = ["Client", "CallToolResult"]

_PROTOCOL = "2025-06-18"


class CallToolResult:
    """What `Client.call_tool` returns."""

    def __init__(self, content, structured_content=None, meta=None, is_error=False):
        self.content, self.structured_content, self.meta, self.is_error = \
            content, structured_content, meta, is_error
        data = structured_content
        if isinstance(data, dict) and set(data) == {"result"}:
            data = data["result"]
        self.data = data

    def __repr__(self):
        return (f"CallToolResult(content={self.content!r}, structured_content={self.structured_content!r}, "
                f"is_error={self.is_error!r})")


def _content(block):
    if isinstance(block, dict) and block.get("type") == "text":
        return TextContent(text=block.get("text"), annotations=block.get("annotations"), _meta=block.get("_meta"))
    return _View(block) if isinstance(block, dict) else block


class RemoteError(Exception):
    """A JSON-RPC error answered by the remote server."""

    def __init__(self, error):
        super().__init__(error.get("message") or "remote error")
        self.code, self.data = error.get("code"), error.get("data")


class Client:
    def __init__(self, transport, *, timeout=30, headers=None, **_):
        if not isinstance(transport, str) or not transport.startswith(("http://", "https://")):
            raise TypeError("this client connects to a streamable HTTP URL (http:// or https://)")
        self.url, self.timeout, self.headers = transport, timeout, dict(headers or {})
        self._session, self._version, self._next, self._depth = None, None, 0, 0
        self.initialize_result = None

    def new(self):
        """A client for the same server with a session of its own."""
        return type(self)(self.url, timeout=self.timeout, headers=self.headers)

    # -- one request, on the calling thread --------------------------------------
    def _post(self, body, wanted=None):
        import json
        import urllib.error
        import urllib.request
        headers = {"Content-Type": "application/json", "Accept": "application/json, text/event-stream",
                   **self.headers}
        if self._session:
            headers["Mcp-Session-Id"] = self._session
        if self._version:
            headers["MCP-Protocol-Version"] = self._version
        request = urllib.request.Request(self.url, json.dumps(body).encode("utf-8"), headers, method="POST")
        try:
            response = urllib.request.urlopen(request, timeout=self.timeout)
        except urllib.error.HTTPError as e:
            text = e.read().decode("utf-8", "replace")
            try:
                error = json.loads(text).get("error")
            except ValueError:
                error = None
            if isinstance(error, dict):
                raise RemoteError(error) from None
            raise RuntimeError(f"HTTP {e.code} from {self.url}: {text[:200]}") from None
        with response:
            session = response.headers.get("Mcp-Session-Id")
            if session:
                self._session = session
            if wanted is None:
                return None
            if "text/event-stream" in (response.headers.get("Content-Type") or ""):
                data = []
                for raw in response:
                    line = raw.decode("utf-8").rstrip("\r\n")
                    if line.startswith("data:"):
                        data.append(line[5:].lstrip(" "))
                    elif not line and data:
                        message, data = json.loads("\n".join(data)), []
                        if message.get("id") == wanted and ("result" in message or "error" in message):
                            return message
                raise RuntimeError("the remote server closed the stream without answering")
            return json.loads(response.read().decode("utf-8"))

    def _request(self, method, params=None):
        self._next += 1
        body = {"jsonrpc": "2.0", "id": self._next, "method": method}
        if params is not None:
            body["params"] = params
        message = self._post(body, self._next)
        if "error" in message:
            raise RemoteError(message["error"])
        return message.get("result") or {}

    def _open(self):
        result = self._request("initialize", {
            "protocolVersion": _PROTOCOL, "capabilities": {},
            "clientInfo": {"name": "tower-mcp", "version": "0.1.0"}})
        self._version = result.get("protocolVersion") or _PROTOCOL
        self.initialize_result = _View(result)
        self._post({"jsonrpc": "2.0", "method": "notifications/initialized"})

    async def _thread(self, fn, *args):
        import asyncio
        return await asyncio.to_thread(fn, *args)

    # -- the session ----------------------------------------------------------------
    async def __aenter__(self):
        self._depth += 1
        if self._depth == 1:
            self._session = self._version = None
            try:
                await self._thread(self._open)
            except BaseException:
                self._depth = 0
                raise
        return self

    async def __aexit__(self, *exc):
        self._depth -= 1
        if self._depth == 0:
            self._session = self._version = None

    def is_connected(self):
        return self._depth > 0

    def _connected(self):
        if self._depth <= 0:
            raise RuntimeError("Client is not connected. Use the 'async with client:' context manager first.")

    async def ping(self):
        self._connected()
        await self._thread(self._request, "ping")
        return True

    async def list_tools_mcp(self):
        """The raw `tools/list` results, all pages, as one list of tool definitions."""
        self._connected()
        tools, cursor = [], None
        while True:
            page = await self._thread(self._request, "tools/list", {"cursor": cursor} if cursor else None)
            tools.extend(page.get("tools") or [])
            cursor = page.get("nextCursor")
            if not cursor:
                return tools

    async def list_tools(self):
        return [_View(tool) for tool in await self.list_tools_mcp()]

    async def call_tool_mcp(self, name, arguments=None, **_):
        """The raw `tools/call` result object."""
        self._connected()
        return await self._thread(self._request, "tools/call", {"name": name, "arguments": arguments or {}})

    async def call_tool(self, name, arguments=None, *, raise_on_error=True, **_):
        result = await self.call_tool_mcp(name, arguments)
        content = [_content(block) for block in result.get("content") or []]
        if result.get("isError"):
            if raise_on_error:
                text = content[0].text if content and isinstance(content[0], TextContent) else "Tool call failed"
                raise ToolError(text)
        return CallToolResult(content, result.get("structuredContent"), result.get("_meta"),
                              bool(result.get("isError")))
