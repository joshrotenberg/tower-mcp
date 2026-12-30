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

## The request context

Add a parameter annotated `Context` to any handler. Calls that only send (progress, logs) return at once;
calls that wait for the client are awaited in an `async def` handler and block the calling thread in a plain one.

```python
from tower_mcp import Context, ToolError

@server.tool
async def summarize(text: str, ctx: Context) -> str:
    await ctx.progress(1, 3, "asking the model")
    ctx.info("summarizing", logger="demo")
    answer = await ctx.sample(f"Summarize: {text}", max_tokens=200)       # sampling/createMessage
    form = await ctx.elicit("Keep it?", {"keep": bool})                   # elicitation/create
    if form["action"] != "accept":
        raise ToolError("discarded")                                      # a result with isError
    return answer["content"]["text"]
```

Also on the context: `auth` (who the engine authenticated, or `None`), `client_info`, `client_capabilities`, `request_meta`, `per_request_meta`, `request_id`,
`can_sample`, `can_elicit`, `is_cancelled()`, `list_roots()`, `notify_resource_updated(uri)`,
`notify_tools_list_changed()`. Over HTTP pass `sampling=True` to `run()` to let handlers send requests to the
client; over stdio it is switched on when a handler uses one of these calls.

## Asking for input on the 2026-07-28 protocol

That protocol has no server-to-client requests. A handler returns `InputRequired` instead, the client answers and
calls again, and the answers are in `ctx.input_responses`. Prompts and resources can always do this; a tool
says so with `mrtr=True`. `ctx.input_required(..., state=...)` signs state to carry between the rounds.

```python
from tower_mcp import InputRequired, elicit_request, sample_request, roots_request

server = Server("demo", request_state_key="a secret of at least 32 bytes ........")

@server.tool(mrtr=True)
def greet(ctx: Context):
    answers = ctx.input_responses or {}
    if "who" in answers:
        return f"Hello, {answers['who']['content']['name']}!"
    return InputRequired(who=elicit_request("Your name?", {"name": str}))
```

## Output schemas and argument conversion

Off by default: a plain `Server` validates arguments against the input schema and returns text.

```python
server = Server("demo", output_schemas=True, coerce_arguments=True)

@server.tool
def area(shape: Shape, scale: float = 1.0) -> Area:   # dataclasses, TypedDicts, enums, pydantic models
    ...
```

- `output_schemas=True`: each tool's `outputSchema` comes from its return annotation, and the result carries
  `structuredContent` to match. A value that is not an object goes under `"result"`.
- `coerce_arguments=True`: arguments become the annotated Python types before the call (`"5"` to `5`, a string
  to `datetime`, `Path`, `UUID`, `Decimal` or an `Enum` member, an object to a dataclass or a pydantic model),
  and an argument the function does not declare is an error.

pydantic is not a dependency and is never imported by this package. If your program imports it, schemas and
validation are pydantic's own; otherwise the package does both for the types the standard library has.

## Coming from FastMCP or the official SDK

Change the imports. The server then runs on this engine and keeps the conventions its clients already see:

```python
from tower_mcp.fastmcp import FastMCP, Context            # was: from fastmcp import FastMCP, Context
from tower_mcp.fastmcp.exceptions import ToolError        # was: from fastmcp.exceptions import ToolError

from tower_mcp.mcpserver import MCPServer, Context        # was: from mcp.server.mcpserver import ...   (mcp 2.x)
from tower_mcp.mcpserver import FastMCP, Context          # was: from mcp.server.fastmcp import ...     (mcp 1.x)
```

These classes are `Server` with one set of conventions each. What they keep, per framework:

| | `tower_mcp.Server` | `tower_mcp.fastmcp.FastMCP` | `tower_mcp.mcpserver.MCPServer` |
|---|---|---|---|
| Tool `title` | only if given | from the name (`get_note` is "Get Note") | only if given |
| Tool `description` | the docstring | docstring without `Args:`/`Returns:`; those describe the parameters | the whole docstring, `""` if none |
| `outputSchema`, `structuredContent` | opt-in | from the return annotation; non-objects under `"result"`; any `dict` result is structured | from the return annotation; non-objects under `"result"` |
| Arguments | validated against the schema | converted (pydantic's lax rules); undeclared ones are an error | converted; undeclared ones are dropped; JSON in a string is decoded |
| Handler exception | `isError` with the message | `Error calling tool 'name': message`; `ToolError` as written | `Error executing tool name` (message only for `ToolError`; always in 1.x) |
| Unknown tool | JSON-RPC `-32602` | `isError`: `Unknown tool: 'name'` | `isError`: `Unknown tool: name` |
| List order | by name | as registered | as registered |
| `ctx.info("m")` sends `data` | `"m"` | `{"msg": "m", "extra": null}` | `"m"` |
| Resource `mimeType` default | none | `text/plain` | `text/plain` |
| Resource failure | `-32603` | `-32603` `Error reading resource 'uri': message` | `-32603` `Error reading resource uri` (1.x: code `0`, with the message) |
| Prompt arguments | strings | non-string parameters arrive as JSON and are described so | converted |
| Default transport of `run()` | HTTP | stdio | stdio |

Also there: `mcp.tool(fn)`, `@mcp.tool("name")`, `add_tool`, `mount`, `lifespan=` and `ctx.lifespan_context`,
`ctx.report_progress`, `ctx.elicit`, `ctx.read_resource`, `ctx.get_state` / `set_state`, `Image`, `Audio`, `File`,
`ToolResult`, `Message`, `PromptResult`, and `tower_mcp.types` (`TextContent`, `ImageContent`, `CallToolResult`...).

What is different from the originals:

- `serverInfo.version` is what you pass as `version=`. FastMCP and mcp 1.x report their own package version
  when none is given; set `TOWER_MCP_SERVER_VERSION` to keep reporting that.
- A prompt without arguments is listed without `arguments`; the originals list `"arguments": []`.
- `roots/list` sent by `ctx.session.list_roots()` carries `"params": {}`; the SDK sends none.
- Texts of validation errors are pydantic's when your program imports pydantic, and shorter ones otherwise.
- `custom_route` is accepted and not served; the SSE transport, middleware, proxying, OpenAPI import and the
  frameworks' own auth providers are not there. Auth is the engine's (`run(auth=...)`, `ctx.auth`).
- The low-level `mcp.server.Server` API and FastMCP 3.x conventions are not covered.

## More

- `@server.tool(task_support="optional")`, `@server.tool(requires={"sampling": {}})`, `input_schema=`,
  `output_schema=`, `annotations=`, `meta=`.
- `Server(..., dynamic=True)`: `add_tool`, `remove_tool`, `add_prompt`, `remove_prompt`, `add_resource`,
  `remove_resource` work while serving, and clients get the `list_changed` notification.
- `server.notify_resource_updated(uri)`, `server.notify_tools_list_changed()`, `server.log(level, data)` from
  outside a request (HTTP).
- `server.skill(path, skill_md, files=...)` and `server.skills_dir(path)` serve Agent Skills (SEP-2640).
- Server options by keyword: `list_ttl_ms`, `read_ttl_ms`, `page_size`, `logging_deprecated`, `extensions`,
  `description`, `website_url`. HTTP options to `run()`: `sampling`, `protocol_versions`, `response_headers`,
  `allowed_hosts`, `allowed_origins`, `session_ttl_secs`, `max_sessions`, `max_body_size`.

## Conformance

`conformance/server.py` is the official suite's fixture server written with this package, and
`conformance/run.sh` runs the suite against it for 2025-11-25, 2025-06-18 and 2026-07-28. Tests:
`python -m unittest discover -s tests`.
