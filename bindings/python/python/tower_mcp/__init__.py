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

__all__ = ["Server", "FastMCP", "MCPServer", "Context", "ToolError", "McpError", "Image", "Audio",
           "InputRequired", "elicit_request", "sample_request", "roots_request", "__version__"]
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

    __slots__ = ("_n", "_loop", "_server")

    def __init__(self, native, loop=None, server=None):
        self._n = native
        self._loop = loop
        self._server = server

    # -- never wait ---------------------------------------------------------
    @property
    def request_id(self):
        return self._n.op("request_id")

    @property
    def client_info(self):
        return self._n.op("client_info")

    @property
    def auth(self):
        """Who is calling, when the server checks credentials: a dict with
        ``subject``, ``client_id``, ``scopes``, ``claims`` and ``token_type``;
        None when the request carried none (or over stdio)."""
        return self._n.op("auth")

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

    @property
    def can_sample(self):
        """Whether ``sample()`` can reach the client on this request."""
        return self._n.op("can_sample")

    @property
    def can_elicit(self):
        """Whether ``elicit()`` can reach the client on this request."""
        return self._n.op("can_elicit")

    @property
    def per_request_meta(self):
        """The 2026-07-28 per-request ``_meta`` (protocol version, client info and
        capabilities), or ``None`` on an older session."""
        return self._n.op("per_request_meta")

    @property
    def client_capabilities(self):
        return self._n.op("client_capabilities")

    def input_required(self, requests=None, *, state=None, **named):
        """Ask the client for more input and have it call again (2026-07-28).

        Return the result from a handler registered with ``mrtr=True``. ``state``
        is any JSON value; it is signed with the server's ``request_state_key``
        and comes back verified from ``ctx.decode_state()`` on the retry.
        """
        token = None if state is None else self._n.op("encode_state", state)
        return InputRequired(requests, request_state=token, **named)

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
        # On the event loop (an async handler) this returns an awaitable. On any
        # other thread (a sync handler, or code an async handler sent to a
        # thread) it blocks that thread until the client answers.
        loop = self._loop
        if loop is not None and _on_loop_thread(loop):
            return self._n.op_async(name, args)
        return self._n.op_blocking(name, args)

    def sample(self, messages, *, max_tokens=1024, **params):
        """``sampling/createMessage``: ask the client's model.

        ``messages`` is a string, a list of strings or message objects, or the
        whole request params object. Other params (``system_prompt``,
        ``temperature``, ``model_preferences``...) go by keyword. Returns the
        result object (``role``, ``content``, ``model``, ``stopReason``).
        """
        return self._wait("sample", _sample_params(messages, max_tokens, params))

    def elicit(self, message, schema=None, **params):
        """``elicitation/create``: ask the user for input through a form.

        ``schema`` is a JSON Schema object, a mapping of field name to type or
        property schema, or a dataclass, TypedDict or pydantic model. Returns
        ``{"action": "accept" | "decline" | "cancel", "content": {...}}``.
        """
        return self._wait("elicit", _elicit_params(message, schema, params))

    def elicit_url(self, message, url, elicitation_id=None):
        """``elicitation/create`` in URL mode: send the user to ``url``."""
        params = {"mode": "url", "message": message, "url": url}
        if elicitation_id is not None:
            params["elicitationId"] = elicitation_id
        return self._wait("elicit", params)

    def list_roots(self):
        return self._wait("list_roots", {})

    def request(self, method, params=None):
        """Any server-to-client request."""
        return self._wait("request", {"method": method, "params": params or {}})


def _elicit_schema(schema):
    if schema is None:
        return {"type": "object", "properties": {}}
    if isinstance(schema, dict):
        if schema.get("type") == "object" and "properties" in schema:
            return schema
        props, required = {}, []
        for name, value in schema.items():
            prop = value if isinstance(value, dict) else _schema_for(value)
            props[name] = prop
            if "default" not in prop:
                required.append(name)
        out = {"type": "object", "properties": props}
        if required:
            out["required"] = required
        return out
    out = {k: v for k, v in _schema_for(schema).items() if k in ("type", "properties", "required")}
    out.setdefault("type", "object")
    out.setdefault("properties", {})
    return out


def _elicit_params(message, schema, extra):
    if isinstance(message, dict):
        return message
    params = {"mode": "form", "message": message, "requestedSchema": _elicit_schema(schema)}
    params.update({_camel(k): v for k, v in extra.items()})
    return params


def _sample_params(messages, max_tokens, extra):
    if isinstance(messages, dict) and "messages" in messages:
        return messages
    if isinstance(messages, (str, dict)):
        messages = [messages]
    out = []
    for message in messages:
        if isinstance(message, dict) and "role" in message:
            block = _content_block(message.get("content"))
            out.append({**message, "content": block} if block is not None else message)
        else:
            out.append({"role": "user", "content": _content_block(message)})
    params = {"messages": out, "maxTokens": max_tokens}
    params.update({_camel(k): v for k, v in extra.items()})
    return params


def elicit_request(message, schema=None, **params):
    """An ``elicitation/create`` request for ``InputRequired``."""
    return {"method": "elicitation/create", "params": _elicit_params(message, schema, params)}


def sample_request(messages, *, max_tokens=1024, **params):
    """A ``sampling/createMessage`` request for ``InputRequired``."""
    return {"method": "sampling/createMessage", "params": _sample_params(messages, max_tokens, params)}


def roots_request():
    """A ``roots/list`` request for ``InputRequired``."""
    return {"method": "roots/list", "params": {}}


def InputRequired(requests=None, *, request_state=None, **named):
    """What a handler returns to ask the client for input and be called again.

    ``requests`` maps a key you choose to ``elicit_request(...)``,
    ``sample_request(...)`` or ``roots_request()``; keyword arguments add more.
    The client answers and repeats the call, and the answers are in
    ``ctx.input_responses`` under the same keys. Works on the 2026-07-28
    protocol, for prompts and resources, and for tools registered with
    ``mrtr=True``. To carry state between the rounds use
    ``ctx.input_required(..., state=...)``, which signs it.
    """
    result = {}
    if requests or named:
        result["inputRequests"] = {**(requests or {}), **named}
    if request_state is not None:
        result["requestState"] = request_state
    return _InputRequired(result)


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
        if hint is Context or (isinstance(hint, str) and hint.split(".")[-1] == "Context") or \
                (isinstance(hint, type) and issubclass(hint, Context)):
            return name
    return None


class Server:
    """An MCP server. Register handlers with the decorators, then ``run()``."""

    # What the server puts on the wire beyond the protocol: None for the plain
    # conventions, or a `_compat.Conventions` (see `output_schemas` below and
    # the `tower_mcp.fastmcp` and `tower_mcp.mcpserver` modules).
    _conv = None
    _context = Context

    def __init__(self, name="tower-mcp", version="0.0.0", *, title=None, instructions=None,
                 output_schemas=False, coerce_arguments=False, **options):
        """Options are engine settings by keyword, among them ``request_state_key``
        (signs ``InputRequired`` state), ``list_ttl_ms`` / ``read_ttl_ms``,
        ``page_size``, ``logging_deprecated`` (a dict with ``since``, ``message``),
        ``extensions`` (identifier to settings), ``dynamic`` (allow adding and
        removing tools, prompts and resources while serving).

        ``output_schemas=True`` derives each tool's ``outputSchema`` from its
        return annotation and returns ``structuredContent`` to match (a value
        that is not an object goes under ``"result"``). ``coerce_arguments=True``
        converts arguments to the annotated Python types before the call
        (``"5"`` to ``5``, a string to ``datetime``, ``Path`` or an ``Enum``,
        an object to a dataclass or a pydantic model) and rejects arguments
        the function does not declare.
        """
        self.name, self.version, self.title, self.instructions = name, version, title, instructions
        if (output_schemas or coerce_arguments) and self._conv is None:
            from . import _compat
            self._conv = _compat.Conventions()
            self._conv.output_schemas = bool(output_schemas)
            self._conv.coerce_arguments = bool(coerce_arguments)
        self._options = options
        self._tools, self._resources, self._templates, self._prompts = [], [], [], []
        self._completion = None
        self._handle = None
        self._loop = None

    # -- registration -------------------------------------------------------
    def tool(self, fn=None, *, name=None, title=None, description=None, input_schema=None,
             output_schema=None, annotations=None, meta=None, mrtr=False, inline=None, raw_args=False,
             task_support=None, requires=None, annotations_extra=None):
        """Register a tool. Use as ``@server.tool`` or ``@server.tool(name=...)``.

        ``mrtr=True`` lets the handler return ``InputRequired``. ``task_support``
        is ``"optional"`` or ``"required"``. ``requires`` is the client
        capabilities the caller must declare, for example ``{"sampling": {}}``.
        ``annotations_extra`` is members of ``annotations`` beyond the ones the
        protocol names, listed with a tool registered before ``start()``.
        Registering after ``start()`` needs ``Server(dynamic=True)``.
        """
        if isinstance(fn, str):
            name, fn = fn, None

        def register(fn):
            if self._conv is not None and not raw_args:
                from . import _compat
                extra = {} if output_schema is None else {"output_schema": output_schema}
                spec, handler = _compat.register_tool(
                    self, fn, name=name, title=title, description=description, input_schema=input_schema,
                    annotations=annotations, meta=meta, inline=inline, mrtr=mrtr, taskSupport=task_support,
                    requiredClientCapabilities=requires, **extra)
                if annotations_extra:
                    spec["annotationsExtra"] = annotations_extra
                self._add(0, self._tools, spec, handler, fn)
                return fn
            ctx_name = None if raw_args else _ctx_param(fn)
            spec = {
                "name": name or fn.__name__,
                "title": title,
                "description": description if description is not None else _doc(fn),
                "inputSchema": input_schema or (None if raw_args else _input_schema(fn, skip=(ctx_name,))),
                "outputSchema": output_schema,
                "annotations": annotations,
                "annotationsExtra": annotations_extra,
                "meta": meta,
                "mrtr": mrtr,
                "taskSupport": task_support,
                "requiredClientCapabilities": requires,
            }
            is_async = _is_async(fn)
            self._add(0, self._tools, spec, (fn, is_async, bool(raw_args), ctx_name, bool(inline)), fn)
            return fn

        return register(fn) if fn is not None else register

    def resource(self, uri, *, name=None, title=None, description=None, mime_type=None, meta=None):
        """Register a resource. A URI with ``{placeholders}`` is a template."""

        def register(fn):
            if self._conv is not None:
                from . import _compat
                template, spec, handler = _compat.register_resource(
                    self, uri, fn, name=name, title=title, description=description, mime_type=mime_type,
                    meta=meta)
                self._add(2 if template else 1, self._templates if template else self._resources,
                          spec, handler, fn)
                return fn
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
                self._add(2, self._templates, {"uriTemplate": uri, **common}, (call, _is_async(fn), True, None, False), fn)
            else:
                def call(args, ctx, fn=fn):
                    return fn(**{ctx_name: ctx}) if ctx_name else fn()
                self._add(1, self._resources, {"uri": uri, **common}, (call, _is_async(fn), True, None, False), fn)
            return fn

        return register

    def prompt(self, fn=None, *, name=None, title=None, description=None, arguments=None, meta=None):
        """Register a prompt. Use as ``@server.prompt`` or ``@server.prompt(name=...)``."""
        if isinstance(fn, str):
            name, fn = fn, None

        def register(fn):
            if self._conv is not None:
                from . import _compat
                spec, handler = _compat.register_prompt(
                    self, fn, name=name, title=title, description=description, arguments=arguments,
                    meta=meta)
                self._add(3, self._prompts, spec, handler, fn)
                return fn
            ctx_name = _ctx_param(fn)
            args = arguments
            if args is None:
                names, defaults, _ = _signature(fn)
                args = [{"name": n, "required": n not in defaults} for n in names if n != ctx_name]
            spec = {"name": name or fn.__name__, "title": title,
                    "description": description if description is not None else _doc(fn),
                    "arguments": args, "meta": meta}
            self._add(3, self._prompts, spec, (fn, _is_async(fn), False, ctx_name, False), fn)
            return fn

        return register(fn) if fn is not None else register

    # -- changing a running server --------------------------------------------
    def _add(self, kind, table, spec, handler, fn):
        handle = self._handle
        if handle is not None and not handle.finished:
            if handler[1] and self._loop is None:
                raise RuntimeError("an async handler was added, but the server was started without an event loop")
            # Handler numbers are positions in these tables.
            index = handle.add(kind, {k: v for k, v in spec.items() if v is not None}, handler)
            assert index == len(table), "handler tables out of step"
        table.append((spec, handler, fn))

    def _remove(self, kind, table, field, key):
        live = self._handle is not None and not self._handle.finished
        if live:
            return self._handle.remove(kind, key)
        kept = [entry for entry in table if entry[0].get(field) != key]
        removed = len(kept) != len(table)
        table[:] = kept
        return removed

    def add_tool(self, fn, **options):
        """Register ``fn`` as a tool; the same options as ``tool``."""
        return self.tool(**options)(fn)

    def remove_tool(self, name):
        """Remove a tool. While serving this needs ``Server(dynamic=True)``, takes
        effect at once, and clients get ``notifications/tools/list_changed``."""
        return self._remove(0, self._tools, "name", name)

    def add_prompt(self, fn, **options):
        return self.prompt(**options)(fn)

    def remove_prompt(self, name):
        return self._remove(3, self._prompts, "name", name)

    def add_resource(self, uri, fn, **options):
        return self.resource(uri, **options)(fn)

    def remove_resource(self, uri):
        if "{" in uri:
            return self._remove(2, self._templates, "uriTemplate", uri)
        return self._remove(1, self._resources, "uri", uri)

    def skill(self, path, skill_md, files=None, *, listed=True):
        """Serve an Agent Skill (``skill://<path>/SKILL.md`` and its files).

        ``files`` maps a path inside the skill to ``str`` or ``bytes``. With
        ``listed=False`` the skill is readable but left out of ``skills/list``.
        """
        entries = {}
        for name, content in (files or {}).items():
            entries[name] = content if isinstance(content, (str, dict)) else {"base64": _b64(bytes(content))}
        self._options.setdefault("skills", []).append(
            {"path": path, "skillMd": skill_md, "files": entries, "unlisted": not listed})
        return self

    def skills_dir(self, path):
        """Serve every skill found under the directory ``path``."""
        self._options.setdefault("skill_dirs", []).append(str(path))
        return self

    def _notify(self, name, args=None):
        handle = self._handle
        return bool(handle is not None and not handle.finished and handle.notify(name, args))

    def notify_tools_list_changed(self):
        """Tell every connected client the tool list changed (HTTP transport).
        Returns whether the transport took the notification."""
        return self._notify("tools_list_changed")

    def notify_prompts_list_changed(self):
        return self._notify("prompts_list_changed")

    def notify_resources_list_changed(self):
        return self._notify("resources_list_changed")

    def notify_resource_updated(self, uri):
        """Tell the clients subscribed to ``uri`` that it changed (HTTP transport)."""
        return self._notify("resource_updated", uri)

    def log(self, level, data, logger=None):
        """Send a log message to every connected client (HTTP transport)."""
        return self._notify("log", {"level": level, "data": data, "logger": logger})

    def completion(self, fn):
        """Register the ``completion/complete`` handler: ``fn(params) -> list[str] | dict``."""
        self._completion = fn
        return fn

    # -- shim callbacks used by the native side ------------------------------
    _tm_jsonable = staticmethod(_jsonable)
    _tm_mcp_error = McpError

    def _tm_context(self, native):
        return self._context(native, self._loop, self)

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
    def _spec(self, http, stdio=False):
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
        if self._conv is not None:
            for key, value in self._conv.engine.items():
                spec.setdefault(key, value)
        if stdio and "stdioClientRequests" not in spec:
            spec["stdioClientRequests"] = self._asks_client()
        # The engine runs each request on a task of its own. Handlers start in
        # the order the requests were read all the same, as in FastMCP and the
        # official SDK; ``Server(stdio_ordered_dispatch=False)`` switches it off.
        if stdio and "stdioOrderedDispatch" not in spec:
            spec["stdioOrderedDispatch"] = True
        return json.dumps({k: v for k, v in spec.items() if v is not None}), tuple(tables)

    def _asks_client(self):
        """Whether a handler sends requests to the client (elicit, sample, roots).

        Over stdio that needs the engine's two-way transport. It answers each
        request as it is read, so it is used only when a handler asks for it;
        ``Server(stdio_client_requests=True | False)`` decides explicitly.
        """
        wanted = {"elicit", "elicit_url", "sample", "list_roots", "create_message"}
        for table in (self._tools, self._resources, self._templates, self._prompts):
            for _, _, fn in table:
                code = getattr(fn, "__code__", None)
                if code is not None and not wanted.isdisjoint(code.co_names) and _ctx_param(fn):
                    return True
        return False

    def _needs_loop(self):
        return any(h[1] for table in (self._tools, self._resources, self._templates, self._prompts)
                   for _, h, _ in table) or (self._completion is not None and _is_async(self._completion))

    def start(self, transport="http", *, host="127.0.0.1", port=8000, path="/mcp", workers=None,
              loop=None, on_exit=None, **http):
        """Start serving on the engine's threads and return a handle (``.port``, ``.stop()``)."""
        options = {"host": host, "port": port, "path": path}
        options.update({_camel(k): v for k, v in http.items()})
        spec, tables = self._spec(options, transport == "stdio")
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


def __getattr__(name):
    # The classes that keep another framework's conventions load on first use.
    if name == "FastMCP":
        from .fastmcp import FastMCP
        return FastMCP
    if name == "MCPServer":
        from .mcpserver import MCPServer
        return MCPServer
    raise AttributeError(f"module {__name__!r} has no attribute {name!r}")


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
        # A whole result; its messages may still use the short forms.
        return {**value, "messages": [_prompt_message(m) for m in value["messages"]]}
    items = value if isinstance(value, (list, tuple)) else [value]
    result = {"messages": [_prompt_message(i) for i in items]}
    if spec.get("description"):
        result["description"] = spec["description"]
    return result
