"""`ProxyClient` and what `FastMCP.as_proxy(...)` returns: the tools of a
remote server, to register here with `Tool.from_tool` and `add_tool`.
Tools only; a remote server's resources and prompts are not re-served."""

from ..client import Client, RemoteError

__all__ = ["ProxyClient", "ProxyTool"]


class ProxyClient(Client):
    """A `Client` whose every use is a session of its own."""


class ProxyTool:
    """A tool of the remote server: its definition and how to call it."""

    def __init__(self, client, definition):
        self._client, self._definition = client, definition
        self.name = definition["name"]
        self.title = definition.get("title")
        self.description = definition.get("description")
        self.parameters = definition.get("inputSchema") or {"type": "object", "properties": {}}
        self.output_schema = definition.get("outputSchema")
        self.annotations = definition.get("annotations")
        self.meta = definition.get("_meta")

    async def run(self, arguments):
        """The remote server's result object for a call. A remote JSON-RPC
        error is raised as `RemoteError`."""
        async with self._client.new() as client:
            return await client.call_tool_mcp(self.name, arguments)


class Proxy:
    def __init__(self, client, name=None):
        self._client, self.name = client, name

    async def list_tools(self, **_):
        async with self._client.new() as client:
            return [ProxyTool(self._client, tool) for tool in await client.list_tools_mcp()]

    async def get_tools(self):
        return {tool.name: tool for tool in await self.list_tools()}

    async def get_tool(self, name, **_):
        return (await self.get_tools()).get(name)
