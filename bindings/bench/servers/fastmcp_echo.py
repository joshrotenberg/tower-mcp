"""Baseline: FastMCP, one tool, default settings."""
import sys
from fastmcp import FastMCP

mcp = FastMCP("echo")


@mcp.tool
def echo(text: str) -> str:
    "Echo the text back."
    return text


if __name__ == "__main__":
    if len(sys.argv) > 1 and sys.argv[1] == "stdio":
        mcp.run(transport="stdio")
    else:
        mcp.run(transport="http", host="127.0.0.1", port=int(sys.argv[2]))
