"""Sample ORIGINAL for the harness selftest: a small FastMCP server.

    python fastmcp_server.py              # stdio
    python fastmcp_server.py --http 8401  # streamable HTTP on 127.0.0.1:8401/mcp
"""

import os
import sys
import time
import uuid
from typing import Literal

from fastmcp import Context, FastMCP
from fastmcp.exceptions import ToolError
from pydantic import BaseModel, Field

mcp = FastMCP("replay-sample-fastmcp", version="1.0.0", instructions="Sample server for the replay harness.")


class Stats(BaseModel):
    count: int
    total: float
    mean: float


@mcp.tool
def add(a: int, b: int) -> int:
    """Add two integers."""
    return a + b


@mcp.tool
def greet(name: str, greeting: str = "Hello", excited: bool = False,
          style: Literal["plain", "shout"] = "plain") -> str:
    """Greet someone, optionally with enthusiasm."""
    text = f"{greeting}, {name}{'!' if excited else '.'}"
    return text.upper() if style == "shout" else text


@mcp.tool
def stats(values: list[float] = Field(description="Numbers to summarise", min_length=1)) -> Stats:
    """Summarise a list of numbers."""
    return Stats(count=len(values), total=sum(values), mean=sum(values) / len(values))


@mcp.tool
def fail(reason: str) -> str:
    """Always fails with the given reason."""
    raise ToolError(f"deliberate failure: {reason}")


@mcp.tool
async def count_to(n: int, ctx: Context) -> str:
    """Count to n (at most 5), reporting progress and logging each step."""
    n = max(0, min(n, 5))
    for i in range(1, n + 1):
        await ctx.report_progress(i, n)
        await ctx.info(f"step {i} of {n}")
    return f"counted to {n}"


@mcp.tool
def append_note(text: str) -> dict:
    """Append a line to notes.txt in the fixture directory and report where it went."""
    path = os.path.join(os.environ["REPLAY_FIXTURE"], "notes.txt")
    with open(path, "a", encoding="utf-8") as fh:
        fh.write(text + "\n")
    with open(path, encoding="utf-8") as fh:
        return {"path": path, "lines": len(fh.read().splitlines())}


@mcp.tool
def issue_token(label: str) -> dict:
    """Issue a fresh token: the token and the time change on every call, the rest does not."""
    return {"label": label, "token": uuid.uuid4().hex, "issued_at": time.time(), "ttl_unit": "s"}


@mcp.tool
def stamp(label: str) -> str:
    """Stamp a label with the current time."""
    return f"{label} stamped at {time.time_ns()} ok"


@mcp.resource("config://app", mime_type="application/json")
def config() -> dict:
    """Static application settings."""
    return {"name": "replay-sample", "features": ["tools", "resources", "prompts"]}


@mcp.resource("notes://{name}")
def note(name: str) -> str:
    """A file from the fixture directory."""
    path = os.path.join(os.environ["REPLAY_FIXTURE"], f"{name}.txt")
    with open(path, encoding="utf-8") as fh:
        return fh.read()


@mcp.prompt
def review(code: str, language: str = "python") -> str:
    """Ask for a code review."""
    return f"Please review this {language} code:\n\n{code}"


if __name__ == "__main__":
    if len(sys.argv) > 2 and sys.argv[1] == "--http":
        mcp.run(transport="http", host="127.0.0.1", port=int(sys.argv[2]), show_banner=False)
    else:
        mcp.run(transport="stdio", show_banner=False)
