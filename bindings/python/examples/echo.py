"""The benchmark server: one tool, default settings."""
import sys
from tower_mcp import Server

server = Server("echo")


@server.tool
def echo(text: str) -> str:
    "Echo the text back."
    return text


if __name__ == "__main__":
    transport = sys.argv[1] if len(sys.argv) > 1 else "http"
    port = int(sys.argv[2]) if len(sys.argv) > 2 else 8000
    server.run(transport=transport, port=port)
