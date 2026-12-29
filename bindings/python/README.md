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

Also on the context: `client_info`, `client_capabilities`, `request_meta`, `per_request_meta`, `request_id`,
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
