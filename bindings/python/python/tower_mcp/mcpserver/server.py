"""`mcp.server.mcpserver.server` of the official SDK, as far as servers import from it."""

from .._frameworks import MCPServer, SDKContext as Context

__all__ = ["MCPServer", "Context", "configure_logging"]


def configure_logging(*args, **kwargs):
    """The SDK configures `logging` when a server is made; this package leaves
    logging alone, so there is nothing to do (servers replace this function)."""
