# tower-mcp for Python

MCP servers in Python on the [tower-mcp](https://github.com/joshrotenberg/tower-mcp) Rust engine.
The engine owns the socket, the protocol, JSON, sessions, streaming and auth. Your code is the handlers.

```python
from tower_mcp import Server

server = Server("demo")

@server.tool
def echo(text: str) -> str:
    "Echo the text back."
    return text

server.run()  # streamable HTTP on http://127.0.0.1:8000/mcp; transport="stdio" for stdio
```
