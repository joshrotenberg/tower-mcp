"""The mixed profile's server on tower-mcp for Python."""
import sys
import time

from tower_mcp import Context, Server

server = Server("mixed")


@server.tool
def echo(text: str) -> str:
    "Echo the text back."
    return text


@server.tool
def slow(steps: int, ctx: Context) -> str:
    "Work for a few milliseconds, reporting progress after each step."
    for i in range(steps):
        time.sleep(0.002)
        ctx.progress(i + 1, steps)
    return f"done {steps}"


@server.resource("config://app", mime_type="application/json")
def config() -> str:
    return '{"debug": false}'


@server.resource("users://{user_id}/profile")
def profile(user_id: str) -> str:
    return f"profile of {user_id}"


if __name__ == "__main__":
    server.run(transport=sys.argv[1], port=int(sys.argv[2]))
