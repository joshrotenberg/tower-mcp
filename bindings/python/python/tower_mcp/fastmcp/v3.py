"""FastMCP 3.x's conventions, for a server written against `fastmcp<4`.

    from tower_mcp.fastmcp.v3 import FastMCP      # was: from fastmcp import FastMCP   (fastmcp 3.x)

Everything else is imported from `tower_mcp.fastmcp` as for 4.x. What 3.x does
differently on the wire: no tool title made from the name, `"default": null`
kept in parameter schemas, a non-string result written as JSON text (a date in
quotes), code 0 for a failed `resources/read` or `prompts/get`, -32002 for a URI
nothing serves, `capabilities.experimental`, and the older note on prompt
arguments that are not strings.
"""

from .._frameworks import FastMCP3 as FastMCP, FastMCPContext as Context

__all__ = ["FastMCP", "Context"]
