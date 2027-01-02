"""FastMCP's API on the tower-mcp engine.

    from tower_mcp.fastmcp import FastMCP, Context      # was: from fastmcp import FastMCP, Context

The server keeps FastMCP's conventions on the wire (tool titles, output
schemas and structured results, error texts, logging data, resource MIME
defaults), so clients see what they saw before. The module paths below
`tower_mcp.fastmcp` mirror the ones commonly imported from `fastmcp`.
"""

from .._frameworks import FastMCP, FastMCPContext as Context, CompatImage as Image, CompatAudio as Audio, File, settings
from .. import ToolError

__all__ = ["FastMCP", "Context", "Image", "Audio", "File", "ToolError", "settings"]
