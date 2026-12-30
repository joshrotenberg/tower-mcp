"""The module paths of the official Python SDK's 1.x line, on the tower-mcp engine.

A server written for mcp 1.x is ported by putting ``tower_mcp.`` in front of
its ``mcp`` imports:

    from tower_mcp.mcp.server.fastmcp import FastMCP, Context   # was: from mcp.server.fastmcp import ...
    from tower_mcp.mcp.server.fastmcp.exceptions import ToolError
    from tower_mcp.mcp.types import ToolAnnotations, TextContent
    import tower_mcp.mcp.types as types

The classes are the ones in `tower_mcp.mcpserver` and `tower_mcp.types`.
"""
