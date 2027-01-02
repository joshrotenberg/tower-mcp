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
Over streamable HTTP, what a call reports (progress, logs) is written on that call's own response, which
becomes SSE with the result as its last event, as FastMCP and the `mcp` SDK do it; a call that reports nothing
is answered with plain JSON. A client that does not accept `text/event-stream` gets JSON and finds the
notifications on the session's GET stream; `server.run(post_notifications=False)` does that for every client.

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

Over stdio, handlers start in the order their requests arrived, also when a client writes several requests at
once (FastMCP and the official SDK do this for async handlers, and mostly for sync ones). `Server(stdio_ordered_dispatch=False)` switches that off; on `echo` it is
worth about 9,850 instead of 7,750 calls per second for a client that sends one call at a time.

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
from tower_mcp.mcp.server.fastmcp import FastMCP, Context # was: from mcp.server.fastmcp import ...     (mcp 1.x)
from tower_mcp.fastmcp.v3 import FastMCP, Context         # was: from fastmcp import ...                (fastmcp 3.x)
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
`Tool.from_function(fn, ...)` and `Prompt.from_function(fn, ...)` for `add_tool` / `add_prompt`, and
`fastmcp.settings` (the paths and `debug`; anything else reads as `None`).

FastMCP's composition features, applied when the server starts (`tower_mcp/fastmcp/_ext.py`):

- `mcp.add_middleware(Middleware())` (`fastmcp.server.middleware`): `on_message`, `on_request`, `on_call_tool`,
  `on_read_resource`, `on_get_prompt`. A hook may change `context.message.arguments` before they are validated,
  catch `ToolError`, and return its own `ToolResult`. `on_initialize` and the list hooks are not called, and a
  call for an unknown tool does not reach the middleware.
- `@lifespan` and `a | b` from `fastmcp.server.lifespan`.
- `tags=` on tools, `Visibility(enabled, tags=..., names=...)` through `mcp.add_transform` or
  `mcp.local_provider.add_transform`; marks added after the server has started are not applied.
- `BM25SearchTransform` and `RegexSearchTransform` (`fastmcp.server.transforms.search`): `tools/list` shows the
  pinned tools, `search_tools` and `call_tool`; the hidden tools stay callable by name (`unlistedTools` in the
  shared core).
- `mount(child, namespace=...)` gives a tool without a title of its own one made from the namespaced name.
- `mcp.add_provider(SkillsDirectoryProvider(dir))` and `SkillCatalogProvider` (`fastmcp.skills`): each file of a
  skill and its `_manifest` are `skill://` resources. The extension's `skills/list` method is not served, and
  a provider with its own `load_skills` is asked at start and after each tool call, not on every request.
- `FileResource`, `icons=[mt.Icon(...)]`, a `{path*}` template variable that spans slashes, `Context | None`
  as the type of the context parameter, `await mcp.get_tool(name)` (`parameters`, `output_schema`, `tags`).

`MCPServer(..., middleware=[...])` and `server.middleware.append(fn)` (mcp 2.x, `async def fn(ctx, call_next)` with
`ctx.method` and `ctx.params`) run around every registered tool, prompt and resource; `MCPError`, `INVALID_PARAMS`
and the annotation names are in `tower_mcp.mcpserver.exceptions`, `tower_mcp.types` and
`tower_mcp.mcpserver.context`. The engine answers a request for an unknown name itself, so the middleware is asked
once at start what it does with an unknown tool: if it raises `MCPError(-32602)`, unknown tools get the engine's
JSON-RPC `-32602` instead of the SDK's `isError` result. The list methods do not pass through the middleware.

FastMCP 3.x differs from 4.x on the wire, so it has its own class (`tower_mcp.fastmcp.v3`; seen with 3.4.18): no
tool title made from the name, `"default": null` kept for a parameter like `title: str = None`, a result that is
not a `str` written as JSON text (a date in quotes), code `0` for a failed `resources/read` or `prompts/get` and
`-32002` for a URI nothing serves, `capabilities.experimental`, and the older note on non-string prompt arguments.

A server that calls another MCP server, or serves one of its tools as its own, keeps doing so:

```python
from tower_mcp.fastmcp.client import Client                 # was: from fastmcp.client import Client
from tower_mcp.fastmcp.server.proxy import ProxyClient      # was: from fastmcp.server.proxy import ProxyClient

async with Client("https://example.com/mcp") as client:
    result = await client.call_tool("search", {"q": "x"})   # .content, .structured_content, .is_error

remote = await FastMCP.as_proxy(ProxyClient("https://example.com/mcp")).get_tool("read")
mcp.add_tool(Tool.from_tool(remote, name="read_page"))      # listed with the remote schema, calls forwarded
```

That client speaks streamable HTTP with the standard library and knows `initialize`, `tools/list` and
`tools/call`; resources and prompts of a remote server are not re-served, and `transform_fn` is not there.

For an mcp 1.x server the rule is to write `tower_mcp.` in front of every `mcp` import of the server role:
`tower_mcp.mcp.types`, `tower_mcp.mcp.server.fastmcp` and under it `.exceptions`, `.prompts.base`,
`.tools.base`, `.utilities.types`, `.utilities.func_metadata`, and `tower_mcp.mcp.server.transport_security`
(`tower_mcp.mcpserver.FastMCP` is the same class). The version the server reports selects what that release
did: before 1.10 tools have no `outputSchema` and results no `structuredContent`, and before 1.7 `initialize`
answers `2024-11-05` (stdio only; over HTTP the engine refuses the session that follows). A subclass that
overrides `list_tools` or `call_tool` answers `tools/list` and `tools/call` with them, and `get_context()`
works inside a request.

What is different from the originals:

- `serverInfo.version` is what you pass as `version=`. FastMCP and mcp 1.x report their own package version
  when none is given. While that package is still installed next to your server the binding reports the same
  (it reads the version from the name of the `.dist-info` directory and imports nothing); once it is gone,
  pass `version=` or set `TOWER_MCP_SERVER_VERSION` to keep reporting it. In the same way `MCPServer` keeps the
  conventions of the installed mcp 2.x release (2.0 to 2.3 indent JSON text and show the rejected input in
  validation errors, 2.4 does neither), and `TOWER_MCP_SDK_VERSION` names the release when `mcp` is not installed.
- A prompt without arguments is listed without `arguments`; the originals list `"arguments": []`.
- `roots/list` sent by `ctx.session.list_roots()` carries `"params": {}`; the SDK sends none.
- Texts of validation errors are pydantic's own when your program imports pydantic. When it does not, the
  binding validates by itself and writes the refusal as pydantic would for the common cases (missing or
  unexpected argument, wrong type for str, int, float, bool, list, dict, `Literal`, `Enum`, `Optional` and
  unions of those), citing the pydantic version that is installed; other cases, or no pydantic installed, get a
  shorter text (`name: Input should be ...`).
- JSON text (a tool result that is not a string, a resource body, a prompt message) is written as the
  framework you came from writes it: compact for FastMCP and mcp 2.4, indented by two for mcp 1.10 to 2.3,
  `json.dumps` defaults for mcp before 1.10 and for FastMCP resources.
- `custom_route` is accepted and not served; the SSE transport, proxying a whole server (`mount` of
  a proxy), OpenAPI import and the frameworks' own auth providers are not there. Auth is the engine's
  (`run(auth=...)`, `ctx.auth`).
- `fastmcp.server.dependencies.get_context()` always raises `RuntimeError` ("no active context"), as FastMCP's
  does outside a request: a handler gets its context as a parameter.
- An unannotated parameter is listed without the `title` FastMCP gives it.
- The low-level `mcp.server.Server` API is not covered.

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
