"""A small tour: sync and async tools, progress, a resource, a template, a prompt."""
import asyncio
import sys
from tower_mcp import Context, Server, ToolError

server = Server("demo", version="0.1.0", instructions="A demo of tower-mcp for Python.")


@server.tool
def add(a: int, b: int = 1) -> int:
    "Add two numbers."
    return a + b


@server.tool
async def slow_count(n: int, ctx: Context) -> str:
    "Count to n, reporting progress."
    for i in range(n):
        await asyncio.sleep(0.05)
        ctx.progress(i + 1, n, f"step {i + 1}")
    return f"counted to {n}"


@server.tool
def fail(reason: str) -> str:
    "Always fails."
    raise ToolError(reason)


@server.tool
def stats(values: list[float]) -> dict:
    "Structured output."
    return {"count": len(values), "sum": sum(values)}


@server.resource("config://app", mime_type="application/json")
def config() -> dict:
    return {"debug": False}


@server.resource("users://{user_id}/profile")
def profile(user_id: str) -> str:
    return f"profile of {user_id}"


@server.prompt
def review(code: str, style: str = "terse") -> str:
    "Ask for a code review."
    return f"Review this code in a {style} style:\n{code}"


if __name__ == "__main__":
    server.run(transport=sys.argv[1] if len(sys.argv) > 1 else "http", port=8000)
