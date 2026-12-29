"""tower-mcp for Python.

The Rust engine owns the socket, the protocol, JSON, sessions, streaming and
auth. Your code is the handlers::

    from tower_mcp import Server

    server = Server("demo")

    @server.tool
    def echo(text: str) -> str:
        "Echo the text back."
        return text

    server.run()                      # streamable HTTP on 127.0.0.1:8000/mcp
    # server.run(transport="stdio")
"""

from . import _native
from ._schema import input_schema as _input_schema, signature as _signature, schema_for as _schema_for

__all__ = ["Server", "FastMCP", "MCPServer", "Context", "ToolError", "McpError", "Image", "Audio", "__version__"]
__version__ = "0.1.0"

_Raw = _native.Raw
_InputRequired = _native.InputRequired
_CO_COROUTINE = 0x80


class ToolError(Exception):
    """Raise from a tool to return a result with ``isError: true`` and this text."""


class McpError(Exception):
    """A JSON-RPC error with an explicit code."""

    def __init__(self, code, message, data=None):
        super().__init__(message)
        self.code, self.message, self.data = code, message, data


class Image:
    """Image content for a tool result or prompt message."""

    def __init__(self, data, mime_type="image/png"):
        self.data, self.mime_type = data, mime_type

    def _content(self):
        return {"type": "image", "data": _b64(self.data), "mimeType": self.mime_type}


class Audio:
    """Audio content for a tool result or prompt message."""

    def __init__(self, data, mime_type="audio/wav"):
        self.data, self.mime_type = data, mime_type

    def _content(self):
        return {"type": "audio", "data": _b64(self.data), "mimeType": self.mime_type}


def _b64(data):
    if isinstance(data, str):
        return data
    import base64
    return base64.b64encode(data).decode("ascii")


def _jsonable(obj):
    """Plain JSON types for anything the native converter does not know."""
    for attr in ("model_dump", "_content"):
        method = getattr(obj, attr, None)
        if method is not None:
            return method(mode="json") if attr == "model_dump" else method()
    if hasattr(obj, "__dataclass_fields__"):
        import dataclasses
        return dataclasses.asdict(obj)
    if isinstance(obj, (bytes, bytearray, memoryview)):
        return _b64(bytes(obj))
    if isinstance(obj, (set, frozenset)):
        return list(obj)
    value = getattr(obj, "value", None)
    if value is not None and type(obj).__mro__[-2].__name__ == "Enum":
        return value
    iso = getattr(obj, "isoformat", None)
    if iso is not None:
        return iso()
    if hasattr(obj, "__fspath__") or type(obj).__name__ in ("UUID", "Decimal"):
        return str(obj)
    if hasattr(obj, "keys") and hasattr(obj, "__getitem__"):
        return {k: obj[k] for k in obj.keys()}
    if hasattr(obj, "__iter__"):
        return list(obj)
    raise TypeError(f"cannot convert {type(obj).__name__} to JSON")


def _content_block(item):
    if isinstance(item, str):
        return {"type": "text", "text": item}
    if isinstance(item, dict) and "type" in item:
        return item
    content = getattr(item, "_content", None)
    if content is not None:
        return content()
    return None


class Context:
    """The request context. Add a parameter annotated ``Context`` to a handler to get it."""

    __slots__ = ("_n", "_on_loop")

    def __init__(self, native, on_loop=False):
        self._n = native
        self._on_loop = on_loop

    # -- never wait ---------------------------------------------------------
    @property
    def request_id(self):
        return self._n.op("request_id")

    @property
    def client_info(self):
        return self._n.op("client_info")

    @property
    def request_meta(self):
        return self._n.op("request_meta")

    @property
    def input_responses(self):
        return self._n.op("input_responses")

    @property
    def request_state(self):
        return self._n.op("request_state")

    def is_cancelled(self):
        return self._n.op("is_cancelled")

    def encode_state(self, state):
        return self._n.op("encode_state", state)

    def decode_state(self, token=None):
        return self._n.op("decode_state", token)

    def progress(self, progress, total=None, message=None):
        """Send ``notifications/progress`` if the client asked for progress."""
        self._n.progress(float(progress), None if total is None else float(total), message)
        return _DONE

    report_progress = progress

    def log(self, level, data, logger=None):
        self._n.op("log", {"level": level, "data": data, "logger": logger})
        return _DONE

    def debug(self, data, logger=None):
        return self.log("debug", data, logger)

    def info(self, data, logger=None):
        return self.log("info", data, logger)

    def warning(self, data, logger=None):
        return self.log("warning", data, logger)

    def error(self, data, logger=None):
        return self.log("error", data, logger)

    def notify_resource_updated(self, uri):
        return self._n.op("notify_resource_updated", uri)

    def notify_tools_list_changed(self):
        return self._n.op("notify_tools_list_changed")

    def notify_prompts_list_changed(self):
        return self._n.op("notify_prompts_list_changed")

    def notify_resources_list_changed(self):
        return self._n.op("notify_resources_list_changed")

    # -- wait for the client -------------------------------------------------
    def _wait(self, name, args=None):
        # In a coroutine this returns an awaitable; in a sync handler it blocks.
        if self._on_loop:
            return self._n.op_async(name, args)
        return self._n.op_blocking(name, args)

    def sample(self, params):
        """``sampling/createMessage``. ``params`` is the request params object."""
        return self._wait("sample", params)

    def elicit(self, params):
        """``elicitation/create``. ``params`` is the request params object."""
        return self._wait("elicit", params)

    def list_roots(self):
        return self._wait("list_roots", {})

    def request(self, method, params=None):
        """Any server-to-client request."""
        return self._wait("request", {"method": method, "params": params or {}})


class _Done:
    """Returned by context calls that finish at once, so ``await ctx.info(...)`` also works."""

    __slots__ = ()

    def __await__(self):
        return
        yield

    def __bool__(self):
        return False


_DONE = _Done()


def _is_async(fn):
    code = getattr(fn, "__code__", None)
    return bool(code and code.co_flags & _CO_COROUTINE)


def _doc(fn):
    doc = getattr(fn, "__doc__", None)
    if not doc:
        return None
    lines = doc.expandtabs().strip().splitlines()
    if len(lines) > 1:
        indent = min((len(l) - len(l.lstrip()) for l in lines[1:] if l.strip()), default=0)
        lines = [lines[0]] + [l[indent:] for l in lines[1:]]
    return "\n".join(lines).strip()


def _ctx_param(fn):
    names, _, hints = _signature(fn)
    for name in names:
        hint = hints.get(name)
        if hint is Context or (isinstance(hint, str) and hint.split(".")[-1] == "Context"):
            return name
    return None


class Server:
    """An MCP server. Register handlers with the decorators, then ``run()``."""

    def __init__(self, name="tower-mcp", version="0.0.0", *, title=None, instructions=None, **options):
        self.name, self.version, self.title, self.instructions = name, version, title, instructions
        self._options = options
        self._tools, self._resources, self._templates, self._prompts = [], [], [], []
        self._completion = None
        self._handle = None
        self._loop = None

    # -- registration -------------------------------------------------------
    def tool(self, fn=None, *, name=None, title=None, description=None, input_schema=None,
             output_schema=None, annotations=None, meta=None, mrtr=False, inline=None, raw_args=False):
        """Register a tool. Use as ``@server.tool`` or ``@server.tool(name=...)``."""
        if isinstance(fn, str):
            name, fn = fn, None

        def register(fn):
            ctx_name = None if raw_args else _ctx_param(fn)
            spec = {
                "name": name or fn.__name__,
                "title": title,
                "description": description if description is not None else _doc(fn),
                "inputSchema": input_schema or (None if raw_args else _input_schema(fn, skip=(ctx_name,))),
                "outputSchema": output_schema,
                "annotations": annotations,
                "meta": meta,
                "mrtr": mrtr,
            }
            is_async = _is_async(fn)
            self._tools.append((spec, (fn, is_async, bool(raw_args), ctx_name, bool(inline)), fn))
            return fn

        return register(fn) if fn is not None else register

    def resource(self, uri, *, name=None, title=None, description=None, mime_type=None, meta=None):
        """Register a resource. A URI with ``{placeholders}`` is a template."""

        def register(fn):
            common = {"name": name or fn.__name__, "title": title,
                      "description": description if description is not None else _doc(fn),
                      "mimeType": mime_type, "meta": meta}
            ctx_name = _ctx_param(fn)
            if "{" in uri:
                def call(args, ctx, fn=fn):
                    kwargs = dict(args["params"])
                    if ctx_name:
                        kwargs[ctx_name] = ctx
                    return fn(**kwargs)
                self._templates.append(({"uriTemplate": uri, **common}, (call, _is_async(fn), True, None, False), fn))
            else:
                def call(args, ctx, fn=fn):
                    return fn(**{ctx_name: ctx}) if ctx_name else fn()
                self._resources.append(({"uri": uri, **common}, (call, _is_async(fn), True, None, False), fn))
            return fn

        return register

    def prompt(self, fn=None, *, name=None, title=None, description=None, arguments=None, meta=None):
        """Register a prompt. Use as ``@server.prompt`` or ``@server.prompt(name=...)``."""
        if isinstance(fn, str):
            name, fn = fn, None

        def register(fn):
            ctx_name = _ctx_param(fn)
            args = arguments
            if args is None:
                names, defaults, _ = _signature(fn)
                args = [{"name": n, "required": n not in defaults} for n in names if n != ctx_name]
            spec = {"name": name or fn.__name__, "title": title,
                    "description": description if description is not None else _doc(fn),
                    "arguments": args, "meta": meta}
            self._prompts.append((spec, (fn, _is_async(fn), False, ctx_name, False), fn))
            return fn

        return register(fn) if fn is not None else register

    def completion(self, fn):
        """Register the ``completion/complete`` handler: ``fn(params) -> list[str] | dict``."""
        self._completion = fn
        return fn

    # -- shim callbacks used by the native side ------------------------------
    _tm_jsonable = staticmethod(_jsonable)
    _tm_mcp_error = McpError

    def _tm_context(self, native):
        return Context(native, self._loop is not None and _on_loop_thread(self._loop))

    @staticmethod
    def _tm_error(exc):
        code = getattr(exc, "code", None)
        if isinstance(code, int) and not isinstance(exc, OSError):
            return code, getattr(exc, "message", None) or str(exc), getattr(exc, "data", None)
        return None, str(exc), None

    @staticmethod
    def _tm_start(coro, done):
        import asyncio
        task = asyncio.ensure_future(coro)
        done.set_task(task)
        task.add_done_callback(done)

    def _tm_convert(self, kind, index, value):
        if kind == 0:
            return _Raw(_tool_result(value))
        if kind == 1 or kind == 2:
            spec = (self._resources if kind == 1 else self._templates)[index][0]
            return _Raw(_resource_result(value, spec))
        if kind == 3:
            return _Raw(_prompt_result(value, self._prompts[index][0]))
        if isinstance(value, (list, tuple)):
            value = {"completion": {"values": list(value)}}
        return _Raw(value)

    # -- running --------------------------------------------------------------
    def _spec(self, http):
        import json
        tables = []
        spec = {"name": self.name, "version": self.version, "title": self.title,
                "instructions": self.instructions, "http": http}
        for key, entries in (("tools", self._tools), ("resources", self._resources),
                             ("templates", self._templates), ("prompts", self._prompts)):
            spec[key] = [{**{k: v for k, v in s.items() if v is not None}, "handler": i}
                         for i, (s, _, _) in enumerate(entries)]
            tables.append([h for _, h, _ in entries])
        completions = []
        if self._completion is not None:
            fn = self._completion
            completions.append((lambda args, ctx: fn(args), _is_async(fn), True, None, False))
            spec["completionHandler"] = 0
        tables.append(completions)
        for key, value in self._options.items():
            spec[_camel(key)] = value
        return json.dumps({k: v for k, v in spec.items() if v is not None}), tuple(tables)

    def _needs_loop(self):
        return any(h[1] for table in (self._tools, self._resources, self._templates, self._prompts)
                   for _, h, _ in table) or (self._completion is not None and _is_async(self._completion))

    def start(self, transport="http", *, host="127.0.0.1", port=8000, path="/mcp", workers=None,
              loop=None, on_exit=None, **http):
        """Start serving on the engine's threads and return a handle (``.port``, ``.stop()``)."""
        options = {"host": host, "port": port, "path": path}
        options.update({_camel(k): v for k, v in http.items()})
        spec, tables = self._spec(options)
        self._loop = loop
        self._handle = _native.start(spec, tables, self, transport, workers, loop, on_exit)
        return self._handle

    def run(self, transport="http", **options):
        """Serve until interrupted (or, for stdio, until stdin closes)."""
        if transport in ("streamable-http", "streamable_http"):
            transport = "http"
        if not self._needs_loop():
            handle = self.start(transport, **options)
            try:
                handle.wait()
            except KeyboardInterrupt:
                pass
            finally:
                handle.stop()
            return
        import asyncio
        loop = asyncio.new_event_loop()
        asyncio.set_event_loop(loop)
        handle = self.start(transport, loop=loop,
                            on_exit=lambda: loop.call_soon_threadsafe(loop.stop), **options)
        try:
            loop.run_forever()
        except KeyboardInterrupt:
            pass
        finally:
            handle.stop()
            loop.close()


FastMCP = Server
MCPServer = Server


def _on_loop_thread(loop):
    import asyncio
    try:
        return asyncio.get_running_loop() is loop
    except RuntimeError:
        return False


def _camel(name):
    head, *rest = name.split("_")
    return head + "".join(part.title() for part in rest)


def _tool_result(value):
    """A CallToolResult for anything a tool returned that is not a str."""
    if value is None:
        return {"content": []}
    if isinstance(value, dict) and "content" in value and isinstance(value["content"], list):
        return value
    block = _content_block(value)
    if block is not None:
        return {"content": [block]}
    if isinstance(value, (list, tuple)):
        blocks = [_content_block(v) for v in value]
        if blocks and all(b is not None for b in blocks):
            return {"content": blocks}
    import json
    plain = _plain(value)
    text = json.dumps(plain, ensure_ascii=False)
    result = {"content": [{"type": "text", "text": text}]}
    if isinstance(plain, dict):
        result["structuredContent"] = plain
    return result


def _plain(value):
    if value is None or isinstance(value, (str, int, float, bool)):
        return value
    if isinstance(value, dict):
        return {str(k): _plain(v) for k, v in value.items()}
    if isinstance(value, (list, tuple)):
        return [_plain(v) for v in value]
    return _plain(_jsonable(value))


def _resource_result(value, spec):
    if isinstance(value, dict) and "contents" in value:
        return value
    uri = spec.get("uri") or spec.get("uriTemplate")
    entry = {"uri": uri}
    if spec.get("mimeType"):
        entry["mimeType"] = spec["mimeType"]
    if isinstance(value, (bytes, bytearray, memoryview)):
        entry["blob"] = _b64(bytes(value))
        entry.setdefault("mimeType", "application/octet-stream")
    else:
        import json
        entry["text"] = json.dumps(_plain(value), ensure_ascii=False)
        entry.setdefault("mimeType", "application/json")
    return {"contents": [entry]}


def _prompt_message(item):
    if isinstance(item, dict) and "role" in item:
        content = item.get("content")
        block = _content_block(content)
        return {"role": item["role"], "content": block if block is not None else content}
    block = _content_block(item)
    if block is None:
        raise TypeError(f"cannot turn {type(item).__name__} into a prompt message")
    return {"role": "user", "content": block}


def _prompt_result(value, spec):
    if isinstance(value, dict) and "messages" in value:
        return value
    items = value if isinstance(value, (list, tuple)) else [value]
    result = {"messages": [_prompt_message(i) for i in items]}
    if spec.get("description"):
        result["description"] = spec["description"]
    return result
