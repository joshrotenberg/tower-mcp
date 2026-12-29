"""The official Python SDK's high-level server API on the tower-mcp engine.

    from tower_mcp.mcpserver import MCPServer, Context   # was: from mcp.server.mcpserver import ...
    from tower_mcp.mcpserver import FastMCP, Context     # was: from mcp.server.fastmcp import ...

`MCPServer` keeps the conventions of mcp 2.x on the wire; `FastMCP` here is
the 1.x class of the same SDK (`mcp.server.fastmcp.FastMCP`), which differs
in its error texts and codes.
"""

from .._frameworks import (MCPServer, SDK1FastMCP as FastMCP, SDKContext as Context, CompatImage as Image,
                           CompatAudio as Audio)

__all__ = ["MCPServer", "FastMCP", "Context", "Image", "Audio"]
