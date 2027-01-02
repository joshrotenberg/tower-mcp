"""FastMCP's server-side composition features on the tower-mcp engine:
middleware, lifespans, visibility and tool-search transforms.

Everything here acts on the Python side, on the handler tables of a
`tower_mcp.fastmcp.FastMCP`, right before the server starts (`prepare`).
The public names are re-exported from `tower_mcp.fastmcp.server.*`.
"""

from .. import McpError, ToolError, _Raw
from .. import _compat
from .._frameworks import ResourceError, ToolResult, _View

FLAG_WRAP_TEXT, FLAG_NO_CTX = _compat.FLAG_WRAP_TEXT, _compat.FLAG_NO_CTX


class _Subscriptable:
    """`Name[...]` in an annotation is the class itself."""

    def __class_getitem__(cls, _):
        return cls


# ---------------------------------------------------------------------------
# Middleware
# ---------------------------------------------------------------------------

class CallNext(_Subscriptable):
    pass


class _Params:
    """The `params` of the request a middleware sees (`context.message`)."""

    def __init__(self, **fields):
        self.__dict__.update(fields)

    def __getattr__(self, name):
        if name.startswith("__"):
            raise AttributeError(name)
        return None


class MiddlewareContext(_Subscriptable):
    def __init__(self, *, message, fastmcp_context=None, source="client", type="request", method=None,
                 timestamp=None):
        if timestamp is None:
            from datetime import datetime, timezone
            timestamp = datetime.now(timezone.utc)
        self.message, self.fastmcp_context, self.source, self.type, self.method, self.timestamp = \
            message, fastmcp_context, source, type, method, timestamp

    def copy(self, **changes):
        fields = dict(message=self.message, fastmcp_context=self.fastmcp_context, source=self.source,
                      type=self.type, method=self.method, timestamp=self.timestamp)
        fields.update(changes)
        return MiddlewareContext(**fields)


_HOOKS = {"tools/call": "on_call_tool", "resources/read": "on_read_resource", "prompts/get": "on_get_prompt"}


class Middleware:
    """Base class with FastMCP's hooks. `on_message` and `on_request` wrap
    every request that reaches a handler; `on_call_tool`, `on_read_resource`
    and `on_get_prompt` wrap their method. The list hooks, `on_initialize`
    and `on_notification` are not run: the engine answers those itself."""

    async def __call__(self, context, call_next):
        hook = _HOOKS.get(context.method)
        handler = call_next
        if hook is not None:
            handler = _bind(getattr(self, hook), handler)
        handler = _bind(self.on_request, handler)
        handler = _bind(self.on_message, handler)
        return await handler(context)

    async def on_message(self, context, call_next):
        return await call_next(context)

    async def on_request(self, context, call_next):
        return await call_next(context)

    async def on_call_tool(self, context, call_next):
        return await call_next(context)

    async def check_resource_access(self, context):
        pass

    async def on_read_resource(self, context, call_next):
        await self.check_resource_access(context)
        return await call_next(context)

    async def on_get_prompt(self, context, call_next):
        return await call_next(context)


def _bind(hook, call_next):
    async def run(context):
        return await hook(context, call_next)
    return run


def _chain(middleware, final):
    handler = final
    for item in reversed(middleware):
        handler = _bind(item, handler)
    return handler


class _Carried(Exception):
    """An error the middleware must not see as a `ToolError` (FastMCP raises
    its own `ValidationError` for bad arguments)."""

    def __init__(self, error):
        self.error = error


class _WireResult(ToolResult):
    """A tool result as the handler made it, readable the way `ToolResult` is."""

    def __init__(self, wire):
        self._wire = wire
        self.content = [_View(c) if isinstance(c, dict) else c for c in wire.get("content", [])]
        self.structured_content = wire.get("structuredContent")
        self.meta = wire.get("_meta")
        self.is_error = bool(wire.get("isError"))

    def _tool_result(self):
        return self._wire


def _wire_of(value, wrap_text):
    if type(value) is str:
        wire = {"content": [{"type": "text", "text": value}]}
        if wrap_text:
            wire["structuredContent"] = {"result": value}
        return wire
    if isinstance(value, _Raw):
        value = value.value
    if isinstance(value, dict) and isinstance(value.get("content"), list):
        return value
    from .. import _tool_result
    return _tool_result(value)


async def _run(call, is_async, args, ctx):
    if is_async:
        return await call(args, ctx)
    import asyncio
    value = await asyncio.get_running_loop().run_in_executor(None, call, args, ctx)
    if hasattr(value, "__await__"):
        value = await value
    return value


def _tool_runner(server, name, handler):
    """`run(args, ctx) -> ToolResult` for one registered tool, through the
    server's middleware."""
    call, is_async = handler[0], handler[1]
    flags = handler[5] if len(handler) > 5 else 0
    wrap_text = bool(flags & FLAG_WRAP_TEXT)
    conv = server._conv
    arguments = getattr(call, "arguments", None)

    async def final(context):
        args = context.message.arguments or {}
        if arguments is not None and conv.coerce_arguments:
            try:
                arguments.validate(dict(args))
            except Exception as e:
                raise _Carried(ToolError(conv.invalid_arguments(
                    name, e, getattr(call, "function_name", None)))) from None
        return _WireResult(_wire_of(await _run(call, is_async, args, ctx=context.fastmcp_context), wrap_text))

    async def run(args, ctx):
        context = MiddlewareContext(message=_Params(name=name, arguments=args), fastmcp_context=ctx,
                                    method="tools/call")
        return await _chain(server._middleware, final)(context)
    return run


def _wrap_tool(server, name, handler):
    run = _tool_runner(server, name, handler)
    changing = any(p._changes() for p in server._providers)
    if changing:
        from .skills import provider as _skills

    async def call(args, ctx=None):
        try:
            result = await run(args, ctx)
        except _Carried as carried:
            raise carried.error from None
        finally:
            if changing:
                # A tool may have changed what the skill providers serve.
                await _skills.refresh(server)
        return _Raw(_result_wire(result))
    for attr in ("revalidate", "arguments", "wraps_result"):
        if hasattr(handler[0], attr):
            setattr(call, attr, getattr(handler[0], attr))
    flags = (handler[5] if len(handler) > 5 else 0) & ~(FLAG_WRAP_TEXT | FLAG_NO_CTX)
    return (call, True, True, None, False, flags)


def _result_wire(result):
    whole = getattr(result, "_tool_result", None)
    if whole is not None:
        return whole()
    return _wire_of(result, False)


def _wrap_other(server, method, key, value, handler):
    """Resources and prompts: the middleware sees the request and passes the
    handler's answer through."""
    call, is_async = handler[0], handler[1]

    async def wrapped(args, ctx=None):
        async def final(context):
            return await _run(call, is_async, args, ctx)
        fields = {key: args.get("uri", value) if key == "uri" else value}
        if key == "name":
            fields["arguments"] = args
        context = MiddlewareContext(message=_Params(**fields), fastmcp_context=ctx, method=method)
        return await _chain(server._middleware, final)(context)
    return (wrapped, True) + tuple(handler[2:])


# ---------------------------------------------------------------------------
# Lifespans
# ---------------------------------------------------------------------------

class Lifespan:
    """`@lifespan`: an async generator function used as the server's lifespan;
    two of them compose with `|`."""

    def __init__(self, fn):
        self._fn = fn

    def __call__(self, server):
        from contextlib import asynccontextmanager
        return asynccontextmanager(self._fn)(server)

    def __or__(self, other):
        return _Composed(self, other)


class ContextManagerLifespan(Lifespan):
    def __call__(self, server):
        return self._fn(server)


class _Composed(Lifespan):
    def __init__(self, left, right):
        self._left, self._right = left, right

    def __call__(self, server):
        from contextlib import asynccontextmanager

        @asynccontextmanager
        async def both(server):
            async with self._left(server) as first, self._right(server) as second:
                merged = dict(first or {})
                merged.update(second or {})
                yield merged
        return both(server)


def lifespan(fn):
    return Lifespan(fn)


# ---------------------------------------------------------------------------
# Transforms
# ---------------------------------------------------------------------------

class Transform:
    pass


class Visibility(Transform):
    """Enable or disable the components that match `names`, `tags` or
    `components` (all of them with `match_all=True`). Marks apply in the
    order they were added; the last one that matches a component decides."""

    def __init__(self, enabled, *, names=None, keys=None, version=None, tags=None, components=None,
                 match_all=False):
        self._enabled = enabled
        self.names = set(names) if names is not None else None
        self.keys = set(keys) if keys is not None else None
        self.tags = set(tags) if tags is not None else None
        self.components = set(components) if components is not None else None
        self.match_all = match_all

    def _matches(self, kind, name, tags):
        if self.match_all:
            return True
        if self.components is not None and kind not in self.components:
            return False
        if self.names is None and self.keys is None and self.tags is None:
            return self.components is not None
        if self.names is not None and name not in self.names:
            return False
        if self.keys is not None and f"{kind}:{name}" not in self.keys and f"{kind}:{name}@" not in self.keys:
            return False
        if self.tags is not None and not (self.tags & tags):
            return False
        return True


def _visible(marks, kind, name, tags):
    enabled = True
    for mark in marks:
        if mark._matches(kind, name, tags):
            enabled = mark._enabled
    return enabled


def _camel_words(text):
    import re
    boundary = re.compile(r"(?<=[a-z0-9])(?=[A-Z])|(?<=[A-Z])(?=[A-Z][a-z]{2})")
    for name in re.findall(r"[^\W_]+", text):
        words = boundary.sub(" ", name)
        if words != name:
            text += f" {words}"
    return text


def _tokens(text):
    import re
    import unicodedata
    return re.findall(r"[^\W_]{2,}", unicodedata.normalize("NFKC", text).casefold())


def _searchable(spec):
    parts = [spec["name"]]
    if spec.get("description"):
        parts.append(spec["description"])
    for name, info in ((spec.get("inputSchema") or {}).get("properties") or {}).items():
        parts.append(name)
        if isinstance(info, dict) and info.get("description"):
            parts.append(info["description"])
    return " ".join(parts)


def _bm25(documents, query, top_k, k1=1.5, b=0.75):
    """Indices of the best `top_k` documents by BM25 Okapi, as FastMCP ranks them."""
    import math
    docs = [_tokens(_camel_words(d)) for d in documents]
    wanted = _tokens(query)
    n = len(docs)
    if not wanted or not n:
        return []
    lengths = [len(d) for d in docs]
    average = sum(lengths) / n
    tf, df = [], {}
    for tokens in docs:
        counts = {}
        for token in tokens:
            counts[token] = counts.get(token, 0) + 1
        for token in counts:
            df[token] = df.get(token, 0) + 1
        tf.append(counts)
    scores = [0.0] * n
    for token in wanted:
        if token not in df:
            continue
        idf = math.log((n - df[token] + 0.5) / (df[token] + 0.5) + 1.0)
        for i in range(n):
            count = tf[i].get(token, 0)
            if count:
                scores[i] += idf * count * (k1 + 1) / (count + k1 * (1 - b + b * lengths[i] / average))
    ranked = sorted(range(n), key=lambda i: scores[i], reverse=True)
    return [i for i in ranked[:top_k] if scores[i] > 0]


def _listed(server, spec, handler=None):
    """A tool definition the way FastMCP's `tools/list` gives it."""
    out = {"name": spec["name"]}
    for key in ("title", "description", "inputSchema", "outputSchema", "annotations"):
        if spec.get(key) is not None:
            out[key] = spec[key]
    if handler is not None and getattr(handler[0], "wraps_result", False) and "outputSchema" in out:
        out["outputSchema"] = {**out["outputSchema"], "x-fastmcp-wrap-result": True}
    meta = dict(spec.get("meta") or {})
    meta["fastmcp"] = {"tags": sorted(server._tags.get(spec["name"], ()))}
    out["_meta"] = meta
    return out


class BaseSearchTransform(Transform):
    """`tools/list` shows the pinned tools, a search tool and a call-tool
    proxy; every other tool stays callable by name and through the proxy."""

    def __init__(self, *, max_results=5, always_visible=None, search_tool_name="search_tools",
                 call_tool_name="call_tool", search_result_serializer=None):
        self._max_results = max_results
        self._always_visible = set(always_visible or [])
        self._search_tool_name, self._call_tool_name = search_tool_name, call_tool_name
        self._serializer = search_result_serializer

    def _search(self, specs, query):
        raise NotImplementedError

    def _search_tool(self, server, catalog):
        raise NotImplementedError

    async def _render(self, server, specs):
        tools = [_listed(server, s, self._handlers.get(s["name"])) for s in specs]
        if self._serializer is None:
            return tools
        result = self._serializer([_View({**t, "parameters": t.get("inputSchema"),
                                          "output_schema": t.get("outputSchema")}) for t in tools])
        if hasattr(result, "__await__"):
            result = await result
        return result

    def _install(self, server):
        import typing
        from .._frameworks import FastMCPContext as Context, NotFoundError
        transform = self
        catalog = [spec for spec, _, _ in server._tools]
        self._handlers = {spec["name"]: handler for spec, handler, _ in server._tools}
        names = {spec["name"] for spec in catalog}
        hidden = [spec for spec in catalog if spec["name"] not in self._always_visible]
        synthetic = {self._call_tool_name, self._search_tool_name}

        async def call_tool(name: typing.Annotated[str, "The name of the tool to call"],
                            arguments: typing.Annotated[typing.Optional[typing.Dict[str, typing.Any]],
                                                        "Arguments to pass to the tool"] = None,
                            ctx: Context = None) -> ToolResult:
            """Call a tool by name with the given arguments.

            Use this to execute tools discovered via search_tools.
            """
            if name in synthetic:
                raise ValueError(f"'{name}' is a synthetic search tool and cannot be called via the call_tool proxy")
            if name not in names:
                raise NotFoundError(f"Unknown tool: {name!r}")
            return await call_tool_by_name(server, name, arguments, ctx)

        server._tool(self._search_tool(server, hidden), name=self._search_tool_name)
        server._tool(call_tool, name=self._call_tool_name)
        return [spec["name"] for spec in hidden]


class BM25SearchTransform(BaseSearchTransform):
    def _search_tool(self, server, hidden):
        import typing
        from .._frameworks import FastMCPContext as Context
        transform = self
        documents = [_searchable(spec) for spec in hidden]

        async def search_tools(query: typing.Annotated[str, "Natural language query to search for tools"],
                               ctx: Context = None) -> typing.Union[str, typing.List[typing.Dict[str, typing.Any]]]:
            """Search for tools using natural language.

            Returns matching tool definitions ranked by relevance,
            in the same format as list_tools.
            """
            found = [hidden[i] for i in _bm25(documents, query, transform._max_results)]
            return await transform._render(server, found)
        return search_tools


class RegexSearchTransform(BaseSearchTransform):
    def _search_tool(self, server, hidden):
        import re
        import typing
        from .._frameworks import FastMCPContext as Context
        transform = self

        async def search_tools(pattern: typing.Annotated[str, "Regex pattern to match against tool names, "
                                                              "descriptions, and parameter names and descriptions"],
                               ctx: Context = None) -> typing.Union[str, typing.List[typing.Dict[str, typing.Any]]]:
            """Search for tools matching a regex pattern.

            Returns matching tool definitions in the same format as list_tools.
            """
            try:
                compiled = re.compile(pattern, re.IGNORECASE)
            except re.error:
                return await transform._render(server, [])
            found = [s for s in hidden if compiled.search(_searchable(s))][:transform._max_results]
            return await transform._render(server, found)
        return search_tools


async def call_tool_by_name(server, name, arguments=None, ctx=None):
    """`FastMCP.call_tool`: run a registered tool and return its `ToolResult`.
    A failure is raised, as the tool's own handler raises it."""
    from .._frameworks import NotFoundError
    runner = server._runners.get(name) if server._runners is not None else None
    if runner is None:
        for spec, handler, _ in server._tools:
            if spec["name"] == name:
                runner = _tool_runner(server, name, handler)
                break
        else:
            raise NotFoundError(f"Unknown tool: {name!r}")
    try:
        return await runner(dict(arguments or {}), ctx)
    except _Carried as carried:
        raise carried.error from None


# ---------------------------------------------------------------------------
# Before the server starts
# ---------------------------------------------------------------------------

def prepare(server):
    """Apply the visibility marks, the tool-search transforms and the
    middleware to the handler tables. Runs once, when the server starts."""
    if server._prepared:
        return
    server._prepared = True
    marks = [t for t in server._transforms if isinstance(t, Visibility)]
    if marks:
        for kind, table, key in (("tool", server._tools, "name"), ("resource", server._resources, "uri"),
                                 ("template", server._templates, "uriTemplate"),
                                 ("prompt", server._prompts, "name")):
            tags = server._tags if kind == "tool" else {}
            table[:] = [entry for entry in table
                        if _visible(marks, kind, entry[0][key], tags.get(entry[0][key], frozenset()))]
    for spec, _, _ in server._templates:
        shown = spec["uriTemplate"]
        if "*}" in shown:
            # FastMCP's `{path*}` spans slashes: `{+path}` for the engine, listed as written.
            import re
            spec["uriTemplate"] = re.sub(r"\{(\w+)\*\}", r"{+\1}", shown)
            server._options.setdefault("listed_templates", {})[spec["uriTemplate"]] = shown
    unlisted = []
    for transform in server._transforms:
        if isinstance(transform, BaseSearchTransform):
            unlisted = transform._install(server)
    if unlisted:
        server._options["unlisted_tools"] = unlisted
    if server._providers:
        from .skills import provider
        provider.install(server)
    if server._middleware or any(p._changes() for p in server._providers):
        server._runners = {}
        for index, (spec, handler, fn) in enumerate(server._tools):
            server._runners[spec["name"]] = _tool_runner(server, spec["name"], handler)
            server._tools[index] = (spec, _wrap_tool(server, spec["name"], handler), fn)
        for table, method, key, field in ((server._resources, "resources/read", "uri", "uri"),
                                          (server._templates, "resources/read", "uri", "uriTemplate"),
                                          (server._prompts, "prompts/get", "name", "name")):
            for index, (spec, handler, fn) in enumerate(table):
                table[index] = (spec, _wrap_other(server, method, key, spec[field], handler), fn)


class Icon(dict):
    """`mcp.types.Icon` by keyword, in either spelling; a dict in wire shape."""

    def __init__(self, src=None, mime_type=None, sizes=None, theme=None, **more):
        mime_type = more.pop("mimeType", mime_type)
        fields = {"src": src, "mimeType": mime_type, "sizes": sizes, "theme": theme, **more}
        super().__init__({k: v for k, v in fields.items() if v is not None})


# Names `mcp.types` gives the request params that middleware annotates with.
CallToolRequestParams = ReadResourceRequestParams = GetPromptRequestParams = InitializeRequest = _Params


class FileResource:
    """`fastmcp.resources.FileResource`: a file read on each request, text
    unless `is_binary` (or the MIME type is not text)."""

    def __init__(self, *, uri, path, name=None, title=None, description=None, mime_type=None,
                 is_binary=False, tags=None, meta=None, **_):
        import pathlib
        self.uri, self.path = str(uri), pathlib.Path(path)
        if not self.path.is_absolute():
            raise ValueError("Path must be absolute")
        self.name, self.title, self.description, self.meta = name, title, description, meta
        self.mime_type = mime_type or "text/plain"
        self.is_binary = is_binary or not self.mime_type.startswith("text/")

    def _register(self, server):
        def read():
            try:
                return self.path.read_bytes() if self.is_binary else self.path.read_text("utf-8")
            except Exception as e:
                raise ResourceError(f"Error reading file {self.path}") from e
        server.resource(self.uri, name=self.name, title=self.title, description=self.description,
                        mime_type=self.mime_type, meta=self.meta)(read)
        return self


class _ToolInfo:
    """What `FastMCP.get_tool` returns: the registered tool, read-only."""

    def __init__(self, spec, handler, fn, tags):
        self.name = self.key = spec["name"]
        self.title, self.description = spec.get("title"), spec.get("description")
        self.parameters = spec.get("inputSchema") or {"type": "object", "properties": {}}
        self.output_schema = spec.get("outputSchema")
        if self.output_schema is not None and getattr(handler[0], "wraps_result", False):
            # FastMCP's mark on a schema that wraps a non-object result under "result".
            self.output_schema = {**self.output_schema, "x-fastmcp-wrap-result": True}
        self.annotations, self.meta = spec.get("annotations"), spec.get("_meta")
        self.tags, self.fn, self.enabled = set(tags), fn, True


def tool_info(server, name):
    server._collect_mounted()
    for spec, handler, fn in server._tools:
        if spec["name"] == name:
            return _ToolInfo(spec, handler, fn, server._tags.get(name, ()))
    return None
