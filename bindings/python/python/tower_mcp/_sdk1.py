"""What servers written for mcp 1.x reach for below `FastMCP`'s decorators:
`get_context()`, the tool manager's `Tool` objects (`parameters`,
`fn_metadata.arg_model`, `run`), and `list_tools` / `call_tool` as methods a
subclass overrides to answer `tools/list` and `tools/call` itself.

Imported by `tower_mcp._frameworks` only when a server uses one of these.
"""

import contextvars

from . import McpError, _Raw, _compat
from ._frameworks import _ArgMetadata, _ManagedTool, _ToolManager

_CONTEXT = contextvars.ContextVar("tower_mcp_sdk1_context", default=None)

RAW_TOOL = "io.tower-mcp/sdk1-requests"


class _NoRequest:
    """`get_context()` outside a request: reading the request fails, as in the SDK."""

    @property
    def request_context(self):
        raise ValueError("Context is not available outside of a request")


def get_context():
    ctx = _CONTEXT.get()
    return ctx if ctx is not None else _NoRequest()


class _ArgMetadata1(_ArgMetadata):
    """1.x servers change `arg_model` in place (its config, then
    `model_rebuild`), so the model read here is the one calls are validated with."""

    @property
    def arg_model(self):
        if self._model is None:
            # 1.x shows the rejected input in validation errors.
            # Named after the function, as the SDK's is (`name=` can make that differ from the tool).
            self._model = _compat.argument_model(
                self._call.arguments, getattr(self._call, "function_name", None) or self._name, False)
            self._call.revalidate(_compat.model_validator(self._model, self._call.arguments))
        return self._model

    @arg_model.setter
    def arg_model(self, model):
        _ArgMetadata.arg_model.fset(self, model)


class Tool1(_ManagedTool):
    """`mcp.server.fastmcp.tools.base.Tool` for a tool the server registered."""

    def __init__(self, entry):
        _ManagedTool.__init__(self, entry)
        self.fn_metadata = _ArgMetadata1(entry[1][0], self.name, entry[0])

    @property
    def parameters(self):
        return self._spec.get("inputSchema")

    @parameters.setter
    def parameters(self, schema):
        self._spec["inputSchema"] = schema

    icons = property(lambda self: self._spec.get("icons"))

    async def run(self, arguments, context=None, convert_result=False):
        """Validate, call and convert as `tools/call` does. The result is the
        whole tool result, which `call_tool` hands back unchanged."""
        if context is None or isinstance(context, _NoRequest):
            context = _CONTEXT.get()
        out = await _ManagedTool.run(self, arguments, context)
        if type(out) is str:
            wire = {"content": [{"type": "text", "text": out}]}
            if getattr(self._entry[1][0], "wraps_result", False):
                wire["structuredContent"] = {"result": out}
            return _Raw(wire)
        return out


class ToolManager1(_ToolManager):
    def _merge(self):
        for entry in self._server._tools:
            if id(entry[0]) not in self._seen and hasattr(entry[1][0], "revalidate"):
                self._seen.add(id(entry[0]))
                self._dict[entry[0]["name"]] = Tool1(entry)
        return self._dict


def overrides(server, base):
    """Whether a subclass answers `tools/list` or `tools/call` itself."""
    cls = type(server)
    return cls.list_tools is not base.list_tools or cls.call_tool is not base.call_tool


_LISTED = ("name", "title", "description", "inputSchema", "outputSchema", "annotations", "icons")


def _listed(tool):
    """The wire form of one entry of `list_tools()`."""
    data = getattr(tool, "_d", None)
    if data is None:
        data = tool if isinstance(tool, dict) else {
            **{key: getattr(tool, key, None) for key in _LISTED},
            "meta": getattr(tool, "meta", None)}
    out = {key: data[key] for key in _LISTED if data.get(key) is not None}
    if "annotations" in out and not isinstance(out["annotations"], dict):
        out["annotations"] = {k: v for k, v in _compat.to_plain(out["annotations"]).items() if v is not None}
    meta = data.get("meta", data.get("_meta"))
    if meta is not None:
        out["_meta"] = meta
    return out


def _called(value):
    """The tool result for what `call_tool` returned, as the SDK's low-level server builds it."""
    if isinstance(value, _Raw):
        return value.value
    whole = _compat._whole_result(value)
    if whole is not None:
        return whole
    structured = None
    if isinstance(value, tuple) and len(value) == 2:
        value, structured = value
    elif isinstance(value, dict):
        import json
        structured = _compat.to_plain(value)
        return {"content": [{"type": "text", "text": json.dumps(structured, indent=2)}],
                "structuredContent": structured}
    elif type(value) is str or not hasattr(value, "__iter__"):
        raise TypeError(f"Unexpected return type from tool: {type(value).__name__}")
    out = {"content": [_compat.block(item) if _compat.is_content(item) else item for item in value]}
    if structured is not None:
        out["structuredContent"] = structured
    return out


def raw_handler(server, base):
    """The handler `rawMethods` sends `tools/list` and `tools/call` to: it asks
    the server's own `list_tools` / `call_tool`, per request."""
    plain_call = type(server).call_tool is base.call_tool
    invalid = server._conv.engine.get("invalidArgumentsError", "Invalid request parameters")

    async def run(args, ctx):
        params = args.get("params") or {}
        token = _CONTEXT.set(ctx)
        try:
            if args.get("method") == "tools/list":
                result = {"tools": [_listed(tool) for tool in await server.list_tools()]}
            else:
                name, arguments = params.get("name"), params.get("arguments")
                if arguments is None:
                    arguments = {}
                elif not isinstance(arguments, dict):
                    raise McpError(-32602, invalid, "")
                try:
                    # 1.x: `call_tool(name, arguments)`; the context is `get_context()`.
                    value = await (server.call_tool(name, arguments, ctx) if plain_call
                                   else server.call_tool(name, arguments))
                    result = _called(value)
                except McpError:
                    raise
                except Exception as exc:
                    result = {"content": [{"type": "text", "text": str(exc)}], "isError": True}
        finally:
            _CONTEXT.reset(token)
        return _Raw({"content": [], "structuredContent": result})

    def call(args, ctx=None):
        return run(args, ctx)

    spec = {"name": RAW_TOOL, "description": "", "inputSchema": {"type": "object"}, "rpcErrors": True,
            "skipInputValidation": True, "skipOutputValidation": True}
    return spec, (call, True, True, None, False, 0)
