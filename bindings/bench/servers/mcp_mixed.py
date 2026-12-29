"""The mixed profile's server on the official `mcp` package."""
import sys

import anyio
from mcp.server.mcpserver import Context, MCPServer

mcp = MCPServer("mixed")


@mcp.tool()
def echo(text: str) -> str:
    "Echo the text back."
    return text


@mcp.tool()
async def slow(steps: int, ctx: Context) -> str:
    "Work for a few milliseconds, reporting progress after each step."
    for i in range(steps):
        await anyio.sleep(0.002)
        await ctx.report_progress(i + 1, steps)
    return f"done {steps}"


@mcp.resource("config://app", mime_type="application/json")
def config() -> str:
    return '{"debug": false}'


@mcp.resource("users://{user_id}/profile")
def profile(user_id: str) -> str:
    return f"profile of {user_id}"


if __name__ == "__main__":
    mcp.run(transport="streamable-http", host="127.0.0.1", port=int(sys.argv[2]))
