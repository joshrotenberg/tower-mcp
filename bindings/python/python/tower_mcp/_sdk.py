"""What servers written for the official SDK (mcp 2.x) reach for below its
decorators: `func_metadata`, the `Tool` class, the tool manager's `_tools`,
and `MCPServer.call_tool` as a method a subclass overrides.

Imported only by a server that uses one of these (through the modules under
`tower_mcp.mcpserver`), so pydantic and inspect are imported here freely: such
a server has imported them already.
"""

import functools
import inspect
import typing

import pydantic

from . import McpError, ToolError, _Raw, _compat
from ._frameworks import ResourceError, UnexpectedToolError, _sdk2_release

_MISSING = _compat._MISSING


class InvalidSignature(Exception):
    pass


class ArgModelBase(pydantic.BaseModel):
    """A model of a function's arguments."""

    # mcp 2.3 began keeping the rejected input out of validation errors.
    model_config = pydantic.ConfigDict(arbitrary_types_allowed=True, hide_input_in_errors=_sdk2_release() > (2, 2))

    def model_dump_one_level(self):
        """The fields as keyword arguments; sub-models stay models."""
        return {(info.alias or name): getattr(self, name) for name, info in type(self).model_fields.items()}


class _Converted:
    """A tool result already in wire form (`FuncMetadata.convert_result`)."""

    def __init__(self, wire):
        self._wire = wire

    content = property(lambda self: self._wire.get("content"))
    structured_content = property(lambda self: self._wire.get("structuredContent"))
    is_error = property(lambda self: bool(self._wire.get("isError")))
    meta = property(lambda self: self._wire.get("_meta"))

    def _tool_result(self):
        return self._wire


class FuncMetadata:
    """A function's argument model and how its result becomes a tool result."""

    def __init__(self, arg_model, output_schema=None, output_model=None, wrap_output=False):
        self.arg_model, self.output_schema, self.output_model = arg_model, output_schema, output_model
        self.wrap_output = wrap_output

    def pre_parse_json(self, data):
        """JSON sent inside a string, for a parameter that is not text, is decoded."""
        out = dict(data)
        fields = {}
        for name, info in self.arg_model.model_fields.items():
            fields[name] = info
            if info.alias:
                fields[info.alias] = info
        for key, value in data.items():
            if key in fields and isinstance(value, str) and fields[key].annotation is not str:
                try:
                    import json
                    parsed = json.loads(value)
                except (ValueError, RecursionError):
                    continue
                if not isinstance(parsed, (str, int, float)):
                    out[key] = parsed
        return out

    def validate_arguments(self, arguments):
        return self.arg_model.model_validate(self.pre_parse_json(arguments)).model_dump_one_level()

    async def call_fn(self, fn, fn_is_async, arguments, arguments_to_pass_directly=None):
        kwargs = {**arguments, **(arguments_to_pass_directly or {})}
        if fn_is_async:
            return await fn(**kwargs)
        import asyncio
        # A plain function runs on a worker thread, as in the SDK.
        return await asyncio.get_running_loop().run_in_executor(None, functools.partial(fn, **kwargs))

    async def call_fn_with_arg_validation(self, fn, fn_is_async, arguments_to_validate,
                                          arguments_to_pass_directly=None, pre_validated=None):
        arguments = pre_validated if pre_validated is not None else self.validate_arguments(arguments_to_validate)
        return await self.call_fn(fn, fn_is_async, arguments, arguments_to_pass_directly)

    def convert_result(self, result):
        if hasattr(result, "_tool_result") or isinstance(result, _Raw):
            return result
        mode = 0 if self.output_schema is None else (2 if self.wrap_output else 1)
        return _Converted(_CONV.result(result, mode))


_CONV = _compat.SDKConventions()


def func_metadata(func, skip_names=(), structured_output=None):
    """The SDK's `func_metadata`: a pydantic model of `func`'s parameters and
    the output schema its return annotation gives."""
    try:
        sig = inspect.signature(func, eval_str=True)
    except NameError as e:
        raise InvalidSignature(f"Unable to evaluate type annotations for callable {func.__name__!r}") from e
    fields = {}
    for param in sig.parameters.values():
        if param.name.startswith("_"):
            raise InvalidSignature(f"Parameter {param.name} of {func.__name__} cannot start with '_'")
        if param.name in skip_names:
            continue
        untyped = param.annotation is inspect.Parameter.empty
        metadata = [pydantic.WithJsonSchema({"type": "string"})] if untyped else []
        name, options = param.name, {}
        if callable(getattr(pydantic.BaseModel, name, None)):
            # A parameter named like a BaseModel method goes under an alias.
            options["alias"], name = name, f"field_{name}"
        annotation = typing.Annotated[(typing.Any if untyped else param.annotation, *metadata,
                                       pydantic.Field(**options))]
        fields[name] = annotation if param.default is inspect.Parameter.empty else (annotation, param.default)
    arg_model = pydantic.create_model(f"{func.__name__}Arguments", __base__=ArgModelBase, **fields)
    returns = sig.return_annotation
    schema, mode = _CONV.output(_MISSING if returns is inspect.Parameter.empty else returns, structured_output)
    return FuncMetadata(arg_model, schema, None if schema is None else returns, mode == 2)


def _context_parameter(fn):
    try:
        return _compat.context_parameter(fn if hasattr(fn, "__code__") else fn.__call__)
    except Exception:
        return None


class Tool:
    """`mcp.server.mcpserver.tools.base.Tool`: a tool as the tool manager holds
    it. A server may build its own (or subclass and override `run`) and put it
    into `server._tool_manager._tools` before the server starts."""

    def __init__(self, *, fn, name, description="", parameters=None, fn_metadata=None, is_async=False,
                 context_kwarg=None, annotations=None, title=None, icons=None, meta=None, **_):
        self.fn, self.name, self.title, self.description = fn, name, title, description
        self.fn_metadata = fn_metadata if fn_metadata is not None else func_metadata(fn)
        self.parameters = parameters if parameters is not None else \
            self.fn_metadata.arg_model.model_json_schema(by_alias=True)
        self.is_async, self.context_kwarg = is_async, context_kwarg
        self.annotations, self.icons, self.meta = annotations, icons, meta

    @property
    def output_schema(self):
        return self.fn_metadata.output_schema

    @classmethod
    def from_function(cls, fn, name=None, title=None, description=None, context_kwarg=None, annotations=None,
                      icons=None, meta=None, structured_output=None):
        name = name or fn.__name__
        if name == "<lambda>":
            raise ValueError("You must provide a name for lambda functions")
        if context_kwarg is None:
            context_kwarg = _context_parameter(fn)
        metadata = func_metadata(fn, skip_names=[context_kwarg] if context_kwarg else [],
                                 structured_output=structured_output)
        return cls(fn=fn, name=name, title=title, description=description or fn.__doc__ or "",
                   parameters=metadata.arg_model.model_json_schema(by_alias=True), fn_metadata=metadata,
                   is_async=_compat._is_async(fn), context_kwarg=context_kwarg, annotations=annotations,
                   icons=icons, meta=meta)

    async def run(self, arguments, context, convert_result=False):
        """Validate, call, convert. Every failure but an `McpError` leaves as a
        `ToolError` whose text starts `Error executing tool <name>`."""
        try:
            validated = self.fn_metadata.validate_arguments(arguments)
        except pydantic.ValidationError as exc:
            raise ToolError(f"Error executing tool {self.name}: {exc}") from exc
        except McpError:
            raise
        except Exception as exc:
            raise UnexpectedToolError(f"Error executing tool {self.name}") from exc
        try:
            direct = {self.context_kwarg: context} if self.context_kwarg is not None else None
            result = await self.fn_metadata.call_fn(self.fn, self.is_async, validated, direct)
            return self.fn_metadata.convert_result(result) if convert_result else result
        except McpError:
            raise
        except UnexpectedToolError as exc:
            raise UnexpectedToolError(f"Error executing tool {self.name}: {exc}") from exc
        except (ToolError, ResourceError) as exc:
            raise ToolError(f"Error executing tool {self.name}: {exc}") from exc
        except Exception as exc:
            raise UnexpectedToolError(f"Error executing tool {self.name}") from exc


def run_registered(tool, call, arguments, context):
    """`Tool.run` for a tool registered with the decorator: the handler the
    engine calls, with a crash told apart from a deliberate failure."""
    async def run():
        try:
            out = call(dict(arguments), context)
            if hasattr(out, "__await__"):
                out = await out
            return out
        except UnexpectedToolError:
            raise
        except ToolError as exc:
            # The handler chains what the function raised only for a crash.
            if exc.__cause__ is not None:
                raise UnexpectedToolError(str(exc)) from exc.__cause__
            raise
    return run()


def tool_entry(server, tool):
    """The engine's (spec, handler, fn) for a `Tool` object the server was
    handed (not one it made from a decorated function)."""
    conv = server._conv
    annotations = tool.annotations
    if annotations is not None and not isinstance(annotations, dict):
        annotations = _compat.to_plain(annotations)
    if annotations is not None:
        annotations = {k: v for k, v in annotations.items() if v is not None}
    spec = {
        "name": tool.name,
        "title": tool.title,
        "description": tool.description if tool.description is not None else conv.empty_description,
        "inputSchema": tool.parameters,
        "outputSchema": tool.output_schema,
        "annotations": annotations,
        "meta": tool.meta,
        "rpcErrors": True,
        "skipInputValidation": True,
        "skipOutputValidation": True if tool.output_schema is not None else None,
    }
    return spec, through_call_tool(server, tool.name, 0), tool.fn


def _wire(conv, value, flags):
    """A handler's return value as the result object of `tools/call`."""
    if isinstance(value, _Raw):
        return value.value
    if type(value) is str:
        out = {"content": [{"type": "text", "text": value}]}
        if flags & _compat.FLAG_WRAP_TEXT:
            out["structuredContent"] = {"result": value}
        return out
    return conv.result(value, 0)


def through_call_tool(server, name, flags):
    """A handler that answers `tools/call` with `server.call_tool`, which a
    subclass may have overridden, inside the extensions' `intercept_tool_call`."""
    conv = server._conv
    interceptors = [e for e in server._extensions
                    if type(e).intercept_tool_call is not Extension.intercept_tool_call]

    async def answer(args, ctx):
        try:
            return await server.call_tool(name, args, ctx)
        except McpError:
            raise
        except ToolError as exc:
            if type(exc) is ToolError:
                raise
            raise ToolError(str(exc)) from exc.__cause__
        except Exception as exc:
            raise ToolError(str(exc)) from exc

    async def run(args, ctx):
        if not interceptors:
            value = await answer(args, ctx)
            return value if isinstance(value, _Raw) or type(value) is str else _Raw(conv.result(value, 0))

        async def last(_):
            # What the SDK's handler returns: a failed call is a result, too.
            try:
                return _Converted(_wire(conv, await answer(args, ctx), flags))
            except ToolError as exc:
                return _Converted({"content": [{"type": "text", "text": str(exc)}], "isError": True})

        from ._frameworks import ServerRequestContext
        meta = (ctx._n.op("request_meta") or {}) if ctx is not None else {}
        params = CallToolRequestParams(name=name, arguments=args, meta=meta)
        step = last
        for extension in reversed(interceptors):
            step = (lambda extension, following: lambda request: extension.intercept_tool_call(
                params, request, following))(extension, step)
        result = await step(ServerRequestContext("tools/call", params, ctx))
        return _Raw(_wire(conv, result, 0))

    def call(args, ctx=None):
        return run(args, ctx)
    # The context goes along even for a tool that takes none: `call_tool` and the interceptors read it.
    return (call, True, True, None, False, flags & ~_compat.FLAG_NO_CTX)


class CallToolRequestParams:
    """The params of one `tools/call`, as an interceptor reads them."""

    def __init__(self, name, arguments=None, meta=None, task=None):
        self.name, self.arguments, self.meta, self.task = name, arguments, meta, task


# -- extensions ---------------------------------------------------------------

class MethodBinding:
    """A request method an extension serves (`mcp.server.extension.MethodBinding`).

    The engine answers only the methods of the protocol, so a bound method is
    kept on the server (`server._extension_methods`) and not served."""

    def __init__(self, method, params_type=None, handler=None, protocol_versions=None):
        self.method, self.params_type, self.handler = method, params_type, handler
        self.protocol_versions = protocol_versions


class ToolBinding:
    def __init__(self, fn, meta=None, kwargs=None):
        self.fn, self.meta, self.kwargs = fn, meta, dict(kwargs or {})


class Extension:
    """`mcp.server.extension.Extension`: subclass, set `identifier`, override
    what applies. `settings()` is advertised under `capabilities.extensions`,
    `tools()` are registered, `intercept_tool_call` wraps every `tools/call`."""

    identifier = None
    requires_extensions = ()
    requires_capabilities = ()

    def settings(self):
        return {}

    def tools(self):
        return ()

    def resources(self):
        return ()

    def methods(self):
        return ()

    def middleware_layers(self):
        return ()

    def on_extensions_registered(self, extensions):
        pass

    async def intercept_tool_call(self, params, ctx, call_next):
        return await call_next(ctx)


def install_extensions(server, extensions):
    """Called by `MCPServer(extensions=[...])`: the settings to advertise."""
    settings = {}
    server._extension_methods = {}
    for extension in extensions:
        if not extension.identifier:
            raise ValueError(f"{type(extension).__name__} has no identifier")
        if extension.identifier in settings:
            raise ValueError(f"Extension {extension.identifier!r} is registered twice")
        settings[extension.identifier] = _compat.to_plain(extension.settings())
        for binding in extension.tools():
            options = dict(binding.kwargs)
            if binding.meta is not None:
                options["meta"] = {**binding.meta, **(options.get("meta") or {})}
            server.add_tool(binding.fn, **options)
        for binding in extension.methods():
            server._extension_methods[binding.method] = binding
    for extension in extensions:
        extension.on_extensions_registered(settings)
    return settings


# -- the low-level server -------------------------------------------------------

class ResourceUpdated:
    """`mcp.server.subscriptions.ResourceUpdated`: the resource at `uri` changed."""

    def __init__(self, uri):
        self.uri = uri


class _Bus:
    """What the SDK's `subscriptions/listen` handler publishes into; here the
    engine keeps the subscriptions and is told that a resource changed."""

    def __init__(self, server):
        self._server = server

    async def publish(self, event):
        uri = getattr(event, "uri", None)
        if uri is not None:
            self._server.notify_resource_updated(str(uri))


class _HandlerEntry:
    def __init__(self, handler, params_type=None):
        self.handler, self.params_type = handler, params_type


RAW_TOOL = "io.tower-mcp/sdk-requests"


class _Subscriber:
    """The session a `resources/subscribe` handler is given. Equal for one
    connection, so a server can keep it as a key, and able to send
    `notifications/resources/updated` after the request has been answered."""

    def __init__(self, ctx):
        self._ctx, self._key = ctx, ctx._n.op("session_key")

    def __eq__(self, other):
        return isinstance(other, _Subscriber) and other._key == self._key

    def __hash__(self):
        return hash(self._key)

    async def send_resource_updated(self, uri):
        # The server keeps the subscriptions, so the engine's filter (its own
        # subscriptions) is passed by; that way exists for stdio only.
        if not self._ctx._n.op("notify_raw", {"method": "notifications/resources/updated",
                                              "params": {"uri": str(uri)}}):
            raise RuntimeError("resource updates of subscriptions the server keeps are sent over stdio only")

    def __getattr__(self, name):
        return getattr(self._ctx.session, name)


class _RawRequest:
    def __init__(self, method, params, ctx):
        self.method, self.params, self._ctx, self.session = method, params, ctx, _Subscriber(ctx)

    request_id = property(lambda self: self._ctx.request_id)


class LowLevelServer:
    """`MCPServer._lowlevel_server`, as far as servers reach into it.

    `add_request_handler` takes `resources/subscribe` and
    `resources/unsubscribe` (the handler answers them and keeps the
    subscriptions, as in the SDK) and `logging/setLevel` (the engine keeps
    the level and answers; the handler is kept in `_request_handlers` and
    not called)."""

    _raw = ("resources/subscribe", "resources/unsubscribe")

    def __init__(self, server):
        self._server = server
        listen = _HandlerEntry(lambda ctx, params: None)
        listen.handler._bus = _Bus(server)
        self._request_handlers = {"subscriptions/listen": listen}

    def add_request_handler(self, method, params_type, handler, **_):
        server = self._server
        if method == "logging/setLevel":
            server._options["logging"] = True
        elif method in self._raw:
            if not any(spec["name"] == RAW_TOOL for spec, _, _ in server._tools):
                spec = {"name": RAW_TOOL, "description": "", "inputSchema": {"type": "object"},
                        "rpcErrors": True, "skipInputValidation": True, "skipOutputValidation": True}
                server._add(0, server._tools, spec, (self._call, True, True, None, False, 0), None)
                server._options["unlisted_tools"] = [*(server._options.get("unlisted_tools") or ()), RAW_TOOL]
            raw = server._options.setdefault("raw_methods", {"tool": RAW_TOOL, "methods": []})
            if method not in raw["methods"]:
                raw["methods"].append(method)
            if method == "resources/subscribe":
                server._options["resource_subscriptions"] = True
        else:
            raise NotImplementedError(f"tower-mcp serves the methods of the protocol itself; {method!r} "
                                      "cannot be given a handler")
        self._request_handlers[method] = _HandlerEntry(handler, params_type)

    def _call(self, args, ctx=None):
        return self._answer(args, ctx)

    async def _answer(self, args, ctx):
        method = args.get("method")
        entry = self._request_handlers.get(method) if method in self._raw else None
        if entry is None:
            # Called by name as a tool, which it is not.
            raise McpError(-32602, f"Unknown tool: {RAW_TOOL}")
        params = args.get("params") or {}
        if hasattr(entry.params_type, "model_validate"):
            try:
                params = entry.params_type.model_validate(params)
            except pydantic.ValidationError as exc:
                raise McpError(-32602, "Invalid request parameters", "") from exc
        result = await entry.handler(_RawRequest(method, params, ctx), params)
        if hasattr(result, "model_dump"):
            result = result.model_dump(by_alias=True, exclude_none=True, mode="json")
        return _Raw({"content": [], "structuredContent": result or {}})

    name = property(lambda self: self._server.name)
    version = property(lambda self: self._server.version)
    instructions = property(lambda self: self._server.instructions)
