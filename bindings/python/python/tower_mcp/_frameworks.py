"""`Server` subclasses that keep the conventions of FastMCP and of the official
Python SDK, so a server written for one of them runs on this engine after
changing its imports. The public names are in `tower_mcp.fastmcp` and
`tower_mcp.mcpserver`."""

import sys

from . import (Audio, Context, Image, McpError, Server, ToolError, _b64, _DONE, _is_async, _sample_params)
from . import _compat
from ._compat import _MISSING

__version__ = "0.1.0"


def _default_version(fallback):
    # A port can state the version the original reported without editing the source.
    os = sys.modules.get("os")
    return (os.environ.get("TOWER_MCP_SERVER_VERSION") if os is not None else None) or fallback


# ---------------------------------------------------------------------------
# Small value types
# ---------------------------------------------------------------------------

class _View:
    """Attribute access to a JSON object, by wire name or snake_case."""

    __slots__ = ("_d",)

    def __init__(self, data):
        self._d = data

    def __getattr__(self, name):
        data = self._d
        if name in data:
            value = data[name]
        else:
            head, *rest = name.split("_")
            camel = head + "".join(p.title() for p in rest)
            if camel not in data:
                if name.startswith("_"):
                    raise AttributeError(name)
                return None
            value = data[camel]
        if isinstance(value, dict):
            return _View(value)
        if isinstance(value, list):
            return [_View(v) if isinstance(v, dict) else v for v in value]
        return value

    def __getitem__(self, key):
        return self._d[key]

    def __repr__(self):
        return f"View({self._d!r})"

    def model_dump(self, **_):
        return self._d


def _media(cls_name, kind, default_mime):
    def __init__(self, path=None, data=None, format=None, annotations=None, mime_type=None):
        if path is None and data is None:
            raise ValueError("Either path or data must be provided")
        if path is not None and data is not None:
            raise ValueError("Only one of path or data can be provided")
        self.path, self.data, self._format, self.annotations = path, data, format, annotations
        self._mime_type = mime_type or self._guess()

    def _guess(self):
        if self._format:
            return f"{kind}/{self._format.lower()}"
        if self.path is not None:
            import mimetypes
            guessed, _ = mimetypes.guess_type(str(self.path))
            if guessed:
                return guessed
        return default_mime

    def _bytes(self):
        if self.data is not None:
            return self.data
        with open(self.path, "rb") as fh:
            return fh.read()

    def _content(self):
        out = {"type": kind, "data": _b64(self._bytes()), "mimeType": self._mime_type}
        if self.annotations:
            out["annotations"] = _compat.to_plain(self.annotations)
        return out

    return type(cls_name, (), {"__init__": __init__, "_guess": _guess, "_bytes": _bytes, "_content": _content,
                               "__doc__": f"{cls_name} content from a file or from bytes."})


CompatImage = _media("Image", "image", "image/png")
CompatAudio = _media("Audio", "audio", "audio/wav")


class File:
    """A file returned from a tool as an embedded resource."""

    def __init__(self, path=None, data=None, format=None, name=None, annotations=None):
        if path is None and data is None:
            raise ValueError("Either path or data must be provided")
        self.path, self.data, self._format, self._name, self.annotations = path, data, format, name, annotations

    def _content(self):
        data = self.data
        if data is None:
            with open(self.path, "rb") as fh:
                data = fh.read()
        mime = None
        if self._format:
            mime = f"text/{self._format}" if self._format in ("plain", "markdown", "html", "csv") \
                else f"application/{self._format}"
        elif self.path is not None:
            import mimetypes
            mime, _ = mimetypes.guess_type(str(self.path))
        mime = mime or "application/octet-stream"
        if self._name:
            name = self._name
        elif self.path is not None:
            name = str(self.path).replace("\\", "/").rsplit("/", 1)[-1].rsplit(".", 1)[0]
        else:
            name = "resource"
        uri = f"file:///{name}.{mime.split('/')[1]}"
        if mime.startswith("text/"):
            resource = {"uri": uri, "mimeType": mime,
                        "text": data.decode("utf-8") if isinstance(data, bytes) else data}
        else:
            resource = {"uri": uri, "mimeType": mime, "blob": _b64(data)}
        return {"type": "resource", "resource": resource}


class ToolResult:
    """A complete tool result: content blocks, structured content, `_meta`."""

    def __init__(self, content=None, structured_content=None, meta=None, is_error=False):
        if content is None and structured_content is None:
            raise ValueError("Either content or structured_content must be provided")
        self.content, self.structured_content, self.meta, self.is_error = \
            content, structured_content, meta, is_error

    def _tool_result(self):
        content = self.content
        structured = self.structured_content
        if structured is not None:
            structured = _compat.to_plain(structured)
        if content is None:
            content = structured
        if _compat.is_content(content):
            blocks = [_compat.block(content)]
        elif isinstance(content, (list, tuple)) and all(_compat.is_content(c) for c in content):
            blocks = [_compat.block(c) for c in content]
        elif isinstance(content, (list, tuple)) and any(_compat.is_content(c) for c in content):
            blocks = [_compat.block(c) if _compat.is_content(c) else _text(c) for c in content]
        elif content is None:
            blocks = []
        else:
            blocks = [_text(content)]
        out = {"content": blocks}
        if structured is not None:
            out["structuredContent"] = structured
        if self.meta:
            out["_meta"] = self.meta
        if self.is_error:
            out["isError"] = True
        return out


def _text(value):
    plain = _compat.to_plain(value)
    return {"type": "text", "text": plain if isinstance(plain, str) else _compat.json_text(plain)}


class CallToolResult(ToolResult):
    """`mcp.types.CallToolResult` by keyword, in either spelling."""

    def __init__(self, content=None, structuredContent=None, isError=False, _meta=None, *,
                 structured_content=None, is_error=None, meta=None):
        super().__init__(content if content is not None else [],
                         structuredContent if structuredContent is not None else structured_content,
                         _meta if _meta is not None else meta,
                         isError if is_error is None else is_error)


def _block_class(name, kind, fields):
    def __init__(self, *args, **kwargs):
        kwargs.pop("type", None)
        for key, value in zip(fields, args):
            kwargs[key] = value
        self.type = kind
        for key in fields:
            setattr(self, key, kwargs.get(key))
        self.annotations = kwargs.get("annotations")
        self.meta = kwargs.get("meta", kwargs.get("_meta"))

    def _content(self):
        out = {"type": kind}
        for key in fields:
            value = getattr(self, key)
            if value is not None:
                out[key] = _compat.to_plain(value) if not isinstance(value, str) else value
        if self.annotations is not None:
            out["annotations"] = _compat.to_plain(self.annotations)
        if self.meta is not None:
            out["_meta"] = self.meta
        return out

    return type(name, (), {"__init__": __init__, "_content": _content})


TextContent = _block_class("TextContent", "text", ("text",))
ImageContent = _block_class("ImageContent", "image", ("data", "mimeType"))
AudioContent = _block_class("AudioContent", "audio", ("data", "mimeType"))
EmbeddedResource = _block_class("EmbeddedResource", "resource", ("resource",))
ResourceLink = _block_class("ResourceLink", "resource_link", ("uri", "name", "description", "mimeType", "title"))


class ToolAnnotations(dict):
    """Tool annotations by keyword (``readOnlyHint=True``...)."""

    def __init__(self, **kwargs):
        super().__init__({k: v for k, v in kwargs.items() if v is not None})

    def __getattr__(self, name):
        return self.get(name)


class Message:
    """A prompt message. `Message("text")` is a user message."""

    def __init__(self, content, role="user", **_):
        self.content, self.role = content, role

    def _message(self):
        content = self.content
        if isinstance(content, str):
            block = {"type": "text", "text": content}
        elif _compat.is_content(content):
            block = _compat.block(content)
        elif isinstance(content, dict) and content.get("type") in _compat._CONTENT_TYPES:
            block = content
        else:
            block = {"type": "text", "text": _compat.json_text(_compat.to_plain(content))}
        return {"role": self.role, "content": block}


class UserMessage(Message):
    def __init__(self, content, **_):
        super().__init__(content, "user")


class AssistantMessage(Message):
    def __init__(self, content, **_):
        super().__init__(content, "assistant")


class PromptMessage(Message):
    """`mcp.types.PromptMessage(role=..., content=...)`."""

    def __init__(self, role="user", content=None, **_):
        super().__init__(content, role)


class PromptResult:
    def __init__(self, messages, description=None, meta=None):
        self.messages, self.description, self.meta = messages, description, meta

    def _prompt_result(self):
        items = [self.messages] if isinstance(self.messages, str) else self.messages
        out = {"messages": [Message(m)._message() if isinstance(m, str) else m._message() for m in items]}
        if self.description is not None:
            out["description"] = self.description
        if self.meta:
            out["_meta"] = self.meta
        return out


class ResourceContent:
    def __init__(self, content, mime_type=None, meta=None):
        self.content, self.mime_type, self.meta = content, mime_type, meta

    def _entry(self, uri, mime):
        entry = {"uri": uri}
        mime = self.mime_type or mime
        content = self.content
        if isinstance(content, (bytes, bytearray)):
            entry["blob"] = _b64(bytes(content))
        else:
            entry["text"] = content if isinstance(content, str) else _compat.json_text(_compat.to_plain(content))
        if mime:
            entry["mimeType"] = mime
        if self.meta:
            entry["_meta"] = self.meta
        return entry


class ResourceResult:
    def __init__(self, contents, meta=None):
        if isinstance(contents, (str, bytes)):
            contents = [ResourceContent(contents)]
        self.contents, self.meta = list(contents), meta

    def _resource_contents(self, uri, mime):
        return [c._entry(uri, mime) for c in self.contents]


class _Elicitation:
    __match_args__ = ("data",)
    action = "accept"

    def __init__(self, data=None):
        self.data = data

    def __repr__(self):
        return f"{type(self).__name__}(data={self.data!r})"


class AcceptedElicitation(_Elicitation):
    pass


class DeclinedElicitation(_Elicitation):
    action = "decline"


class CancelledElicitation(_Elicitation):
    action = "cancel"


# ---------------------------------------------------------------------------
# Errors
# ---------------------------------------------------------------------------

class FastMCPError(Exception):
    pass


class ResourceError(FastMCPError):
    pass


class PromptError(FastMCPError):
    pass


class NotFoundError(FastMCPError):
    pass


class ValidationError(FastMCPError):
    pass


class ClientError(Exception):
    pass


# ---------------------------------------------------------------------------
# Context
# ---------------------------------------------------------------------------

class _Session:
    """The part of the SDK's `ServerSession` that handlers use."""

    __slots__ = ("_ctx",)

    def __init__(self, ctx):
        self._ctx = ctx

    async def create_message(self, messages, *, max_tokens=1024, **params):
        plain = [_compat.to_plain(m) if not isinstance(m, dict) else m for m in messages]
        result = self._ctx._wait("sample", _sample_params(plain, max_tokens, _camel_none(params)))
        if hasattr(result, "__await__"):
            result = await result
        return _View(result)

    async def list_roots(self):
        result = self._ctx._wait("list_roots", {})
        if hasattr(result, "__await__"):
            result = await result
        return _View(result)

    async def send_log_message(self, level, data, logger=None, related_request_id=None):
        self._ctx._n.op("log", {"level": level, "data": _compat.to_plain(data), "logger": logger})

    async def send_progress_notification(self, progress_token, progress, total=None, message=None, **_):
        self._ctx._n.progress(float(progress), None if total is None else float(total), message)

    async def send_resource_updated(self, uri):
        self._ctx._n.op("notify_resource_updated", str(uri))

    async def send_resource_list_changed(self):
        self._ctx._n.op("notify_resources_list_changed")

    async def send_tool_list_changed(self):
        self._ctx._n.op("notify_tools_list_changed")

    async def send_prompt_list_changed(self):
        self._ctx._n.op("notify_prompts_list_changed")

    @property
    def client_params(self):
        info = self._ctx._n.op("client_info")
        return _View({"clientInfo": info, "capabilities": self._ctx._n.op("client_capabilities") or {}})

    def check_client_capability(self, capability):
        have = self._ctx._n.op("client_capabilities") or {}
        wanted = _compat.to_plain(capability) if not isinstance(capability, dict) else capability
        return all(key in have for key, value in wanted.items() if value is not None)


def _camel_none(params):
    return {k: v for k, v in params.items() if v is not None}


class _RequestContext:
    __slots__ = ("_ctx",)

    def __init__(self, ctx):
        self._ctx = ctx

    @property
    def lifespan_context(self):
        return self._ctx._server._lifespan_state

    @property
    def request_id(self):
        return self._ctx.request_id

    @property
    def session(self):
        return self._ctx.session

    @property
    def meta(self):
        meta = self._ctx._n.op("request_meta") or {}
        return _View(meta)

    @property
    def request(self):
        return None


class CompatContext(Context):
    """What FastMCP's and the SDK's `Context` have in common."""

    __slots__ = ()

    @property
    def request_id(self):
        return str(self._n.op("request_id"))

    @property
    def client_id(self):
        return None

    @property
    def session_id(self):
        return self._n.op("session_key")

    @property
    def session(self):
        return _Session(self)

    @property
    def request_context(self):
        return _RequestContext(self)

    @property
    def lifespan_context(self):
        return self._server._lifespan_state

    @property
    def fastmcp(self):
        return self._server

    mcp_server = fastmcp

    def _log(self, level, message, logger_name, extra):
        self._n.op("log", {"level": level, "data": self._server._conv.log_data(message, extra),
                           "logger": logger_name})
        return _DONE

    def report_progress(self, progress, total=None, message=None):
        self._n.progress(float(progress), None if total is None else float(total), message)
        return _DONE

    async def read_resource(self, uri):
        return await self._server._read_resource(str(uri), self)

    async def _elicit(self, message, kind):
        from . import _elicit_params
        schema, unwrap = _elicit_shape(kind)
        result = self._wait("elicit", _elicit_params(message, schema, {}))
        if hasattr(result, "__await__"):
            result = await result
        action = result.get("action")
        if action == "accept":
            return AcceptedElicitation(unwrap(result.get("content") or {}))
        return DeclinedElicitation() if action == "decline" else CancelledElicitation()

    async def elicit_url(self, message, url, elicitation_id=None):
        params = {"mode": "url", "message": message, "url": url}
        if elicitation_id is not None:
            params["elicitationId"] = elicitation_id
        result = self._wait("elicit", params)
        if hasattr(result, "__await__"):
            result = await result
        return _View(result)

    async def sample(self, messages, system_prompt=None, temperature=None, max_tokens=None,
                     model_preferences=None, **params):
        params.update(systemPrompt=system_prompt, temperature=temperature)
        if model_preferences is not None:
            hints = [model_preferences] if isinstance(model_preferences, str) else model_preferences
            params["modelPreferences"] = model_preferences if isinstance(model_preferences, dict) else \
                {"hints": [{"name": h} for h in hints]}
        result = self._wait("sample", _sample_params(messages, max_tokens or 512, _camel_none(params)))
        if hasattr(result, "__await__"):
            result = await result
        content = result.get("content")
        view = _View(result)
        if isinstance(content, dict) and content.get("type") == "text":
            return _View({**result, "text": content.get("text")})
        return view

    async def list_roots(self):
        result = self._wait("list_roots", {})
        if hasattr(result, "__await__"):
            result = await result
        return [_View(r) for r in result.get("roots", [])]


def _elicit_shape(kind):
    """(requestedSchema, function from the accepted content to the value)."""
    if kind is None:
        return {"type": "object", "properties": {}}, lambda content: None
    if isinstance(kind, list):
        return ({"type": "object", "properties": {"value": {"enum": list(kind), "title": "Value", "type": "string"}},
                 "required": ["value"]}, lambda content: content.get("value"))
    if isinstance(kind, dict):
        return kind, lambda content: content
    if isinstance(kind, type) and hasattr(kind, "model_json_schema"):
        return kind.model_json_schema(), lambda content: kind.model_validate(content)
    schema = _compat.type_schema(kind)
    if schema is not None and _compat.is_object_schema(schema):
        convert = _compat.coercer(kind)
        return schema, (lambda content: convert(content)) if convert else (lambda content: content)
    convert = _compat.coercer(kind)
    return ({"type": "object", "properties": {"value": {**(schema or {}), "title": "Value"}}, "required": ["value"]},
            lambda content: convert(content.get("value")) if convert else content.get("value"))


class FastMCPContext(CompatContext):
    """`fastmcp.Context`."""

    __slots__ = ()

    def log(self, message, level=None, logger_name=None, extra=None):
        return self._log(level or "info", message, logger_name, extra)

    def debug(self, message, logger_name=None, extra=None):
        return self._log("debug", message, logger_name, extra)

    def info(self, message, logger_name=None, extra=None):
        return self._log("info", message, logger_name, extra)

    def warning(self, message, logger_name=None, extra=None):
        return self._log("warning", message, logger_name, extra)

    def error(self, message, logger_name=None, extra=None):
        return self._log("error", message, logger_name, extra)

    async def elicit(self, message, response_type=None, **_):
        if response_type is None:
            raise ValueError("ctx.elicit() requires a response_type")
        return await self._elicit(message, response_type)

    def _state(self):
        key = self._n.op("session_key") or "-"
        return self._server._session_state.setdefault(key, {})

    async def get_state(self, key):
        return self._state().get(key)

    async def set_state(self, key, value, **_):
        self._state()[key] = value

    async def delete_state(self, key):
        self._state().pop(key, None)


class SDKContext(CompatContext):
    """`mcp.server.mcpserver.Context` (and `mcp.server.fastmcp.Context`)."""

    __slots__ = ()

    def log(self, level, message, *, logger_name=None, extra=None):
        return self._log(level, message, logger_name, extra)

    def debug(self, message, *, logger_name=None, **extra):
        return self._log("debug", message, logger_name, extra or None)

    def info(self, message, *, logger_name=None, **extra):
        return self._log("info", message, logger_name, extra or None)

    def warning(self, message, *, logger_name=None, **extra):
        return self._log("warning", message, logger_name, extra or None)

    def error(self, message, *, logger_name=None, **extra):
        return self._log("error", message, logger_name, extra or None)

    async def elicit(self, message, schema=None):
        return await self._elicit(message, schema)


# ---------------------------------------------------------------------------
# Servers
# ---------------------------------------------------------------------------

def _template_pattern(template):
    import re
    out, pos = "", 0
    for match in re.finditer(r"\{([^}]+)\}", template):
        out += re.escape(template[pos:match.start()])
        name = match.group(1)
        out += f"(?P<{name.rstrip('*')}>.+)" if name.endswith("*") else f"(?P<{name}>[^/]+)"
        pos = match.end()
    return re.compile(out + re.escape(template[pos:]) + "$")


class CompatServer(Server):
    """Shared by `FastMCP` and `MCPServer`."""

    _conv_class = _compat.Conventions
    _context = CompatContext
    _engine_options = ("request_state_key", "list_ttl_ms", "read_ttl_ms", "page_size", "dynamic",
                       "extensions", "description", "website_url", "stdio_client_requests", "logging")

    def _setup(self, name, version, instructions, title, lifespan, options, **http):
        engine = {k: options.pop(k) for k in self._engine_options if options.get(k) is not None}
        self._conv = self._conv_class()
        Server.__init__(self, name or type(self).__name__, version, title=title, instructions=instructions,
                        **engine)
        self._lifespan, self._lifespan_state = lifespan, None
        self._session_state = {}
        self._mounted, self._routes = [], []
        self._http = {k: v for k, v in http.items() if v is not None}
        self.dependencies = options.pop("dependencies", None) or []
        # Everything else (debug, log_level, middleware, auth providers of the
        # original framework...) has no meaning here.
        self._ignored = options

    # -- registration ---------------------------------------------------------
    def _tool(self, fn, **options):
        spec, handler = _compat.register_tool(self, fn, **options)
        self._add(0, self._tools, spec, handler, fn)
        return fn

    def add_tool(self, fn, name=None, **options):
        target = getattr(fn, "fn", fn)
        self._tool(target, name=name, **_tool_options(options))
        return fn

    def remove_tool(self, name):
        return Server.remove_tool(self, name)

    def resource(self, uri, *, name=None, title=None, description=None, mime_type=None, meta=None,
                 annotations=None, **_):
        if callable(uri):
            raise TypeError("resource() needs a URI: use @mcp.resource('scheme://path')")

        def register(fn):
            template, spec, handler = _compat.register_resource(
                self, uri, fn, name=name, title=title, description=description, mime_type=mime_type,
                meta=meta, annotations=_annotations(annotations))
            self._add(2 if template else 1, self._templates if template else self._resources, spec, handler, fn)
            return fn
        return register

    def add_resource(self, resource, fn=None, **options):
        if fn is None and callable(resource):
            raise TypeError("add_resource() needs a URI and a function here: add_resource(uri, fn)")
        return self.resource(resource, **options)(fn)

    def _prompt(self, fn, **options):
        spec, handler = _compat.register_prompt(self, fn, **options)
        self._add(3, self._prompts, spec, handler, fn)
        return fn

    def add_prompt(self, fn, name=None, **options):
        return self._prompt(getattr(fn, "fn", fn), name=name, **_prompt_options(options))

    def custom_route(self, path, methods=None, **_):
        """Accepted so a ported server imports; the route is not served (the
        engine serves the MCP endpoint only)."""
        def register(fn):
            self._routes.append((path, methods, fn))
            return fn
        return register

    def mount(self, server=None, prefix=None, namespace=None, **_):
        """Serve another server's tools, resources and prompts from this one,
        with `namespace` (or `prefix`) in front of their names."""
        if isinstance(server, str) and isinstance(prefix, Server):
            server, prefix = prefix, server
        self._mounted.append((namespace or prefix, server))

    async def import_server(self, server, prefix=None, **_):
        self.mount(server, prefix)

    def _collect_mounted(self):
        for namespace, child in self._mounted:
            child._collect_mounted()
            for spec, handler, fn in child._tools:
                name = f"{namespace}_{spec['name']}" if namespace else spec["name"]
                self._add(0, self._tools, {**spec, "name": name}, handler, fn)
            for spec, handler, fn in child._prompts:
                name = f"{namespace}_{spec['name']}" if namespace else spec["name"]
                self._add(3, self._prompts, {**spec, "name": name}, handler, fn)
            for key, table, kind in (("uri", child._resources, 1), ("uriTemplate", child._templates, 2)):
                for spec, handler, fn in table:
                    uri = spec[key]
                    if namespace:
                        scheme, _, rest = uri.partition("://")
                        uri = f"{scheme}://{namespace}/{rest}"
                    self._add(kind, self._templates if kind == 2 else self._resources,
                              {**spec, key: uri}, handler, fn)
        self._mounted = []

    # -- introspection ----------------------------------------------------------
    async def list_tools(self, **_):
        self._collect_mounted()
        return [_View({**spec, "parameters": spec.get("inputSchema"), "fn": fn, "key": spec["name"]})
                for spec, _, fn in self._tools]

    async def get_tools(self):
        return {tool.name: tool for tool in await self.list_tools()}

    async def get_tool(self, name, **_):
        return (await self.get_tools()).get(name)

    async def list_resources(self, **_):
        return [_View({**spec, "fn": fn}) for spec, _, fn in self._resources]

    async def list_resource_templates(self, **_):
        return [_View({**spec, "fn": fn}) for spec, _, fn in self._templates]

    async def list_prompts(self, **_):
        return [_View({**spec, "fn": fn}) for spec, _, fn in self._prompts]

    async def _read_resource(self, uri, ctx):
        found = None
        for spec, handler, _ in self._resources:
            if spec["uri"] == uri:
                found = (spec, handler, {"uri": uri})
                break
        else:
            for spec, handler, _ in self._templates:
                match = _template_pattern(spec["uriTemplate"]).match(uri)
                if match:
                    found = (spec, handler, {"uri": uri, "params": match.groupdict()})
                    break
        if found is None:
            raise ResourceError(f"Unknown resource: {uri}")
        spec, handler, args = found
        result = handler[0](args, ctx)
        if hasattr(result, "__await__"):
            result = await result
        contents = [ReadResourceContents(c.get("text") if "text" in c else _unb64(c.get("blob", "")),
                                         c.get("mimeType")) for c in result.value["contents"]]
        return self._read_result(contents)

    def _read_result(self, contents):
        return contents

    # -- running ----------------------------------------------------------------
    def _needs_loop(self):
        return self._lifespan is not None or Server._needs_loop(self)

    def _options_for(self, transport, options):
        http = dict(self._http)
        for key in ("host", "port", "path"):
            if options.get(key) is not None:
                http[key] = options[key]
        if options.get("streamable_http_path"):
            http["path"] = options["streamable_http_path"]
        if transport != "stdio":
            http.setdefault("sampling", True)
        return http

    def _transport(self, transport):
        transport = transport or self._conv.default_transport
        if transport in ("streamable-http", "streamable_http", "http"):
            return "http"
        if transport == "sse":
            raise ValueError("the SSE transport is not available: use \"http\" (streamable HTTP) or \"stdio\"")
        return transport

    def start(self, transport=None, **options):
        self._collect_mounted()
        return Server.start(self, self._transport(transport), **options)

    def run(self, transport=None, **options):
        transport = self._transport(transport)
        http = {} if transport == "stdio" else self._options_for(transport, options)
        if not self._needs_loop():
            handle = self.start(transport, **http)
            try:
                handle.wait()
            except KeyboardInterrupt:
                pass
            finally:
                handle.stop()
            return
        import asyncio
        try:
            asyncio.run(self._serve(transport, http))
        except KeyboardInterrupt:
            pass

    async def _serve(self, transport, http):
        import asyncio
        loop = asyncio.get_running_loop()
        stopped = asyncio.Event()
        manager = self._lifespan(self) if self._lifespan is not None else None
        if manager is not None:
            self._lifespan_state = await manager.__aenter__()
        try:
            handle = self.start(transport, loop=loop,
                                on_exit=lambda: loop.call_soon_threadsafe(stopped.set), **http)
            try:
                await stopped.wait()
            finally:
                handle.stop()
        finally:
            if manager is not None:
                await manager.__aexit__(None, None, None)

    async def run_async(self, transport=None, **options):
        transport = self._transport(transport)
        await self._serve(transport, {} if transport == "stdio" else self._options_for(transport, options))

    async def run_stdio_async(self, **_):
        await self._serve("stdio", {})

    async def run_http_async(self, transport="http", **options):
        await self._serve("http", self._options_for("http", options))

    run_streamable_http_async = run_http_async


class ReadResourceContents:
    def __init__(self, content, mime_type=None):
        self.content, self.mime_type = content, mime_type


def _unb64(text):
    import base64
    return base64.b64decode(text)


def _annotations(annotations):
    if annotations is None or isinstance(annotations, dict):
        return annotations
    return {k: v for k, v in _compat.to_plain(annotations).items() if v is not None}


_TOOL_KEYS = ("title", "description", "annotations", "meta", "output_schema", "structured_output")


def _tool_options(options):
    return {k: options[k] for k in _TOOL_KEYS if k in options}


def _prompt_options(options):
    return {k: options[k] for k in ("title", "description", "meta") if k in options}


class FastMCP(CompatServer):
    """A `Server` with FastMCP's conventions: the same tool titles, output
    schemas, structured results, error texts, logging data and resource
    defaults as a server written with the `fastmcp` package."""

    _conv_class = _compat.FastMCPConventions
    _context = FastMCPContext

    def __init__(self, name=None, instructions=None, *, version=None, lifespan=None, tools=None,
                 mask_error_details=None, title=None, host=None, port=None, **options):
        self._setup(name, str(version) if version is not None else _default_version(__version__),
                    instructions, title, lifespan, options, host=host, port=port)
        if mask_error_details:
            self._conv.mask_errors = True
        for fn in tools or ():
            self.add_tool(fn)

    def tool(self, name_or_fn=None, *, name=None, title=None, description=None, tags=None,
             output_schema=_MISSING, annotations=None, meta=None, enabled=None, exclude_args=None, **_):
        """`@mcp.tool`, `@mcp.tool()`, `@mcp.tool("name")`, `mcp.tool(fn, name=...)`."""
        options = dict(title=title, description=description, annotations=annotations,
                       meta=meta, output_schema=output_schema)
        if callable(name_or_fn):
            return self._tool(name_or_fn, name=name, **options)
        name = name_or_fn if isinstance(name_or_fn, str) else name
        return lambda fn: self._tool(fn, name=name, **options)

    def prompt(self, name_or_fn=None, *, name=None, title=None, description=None, tags=None, meta=None, **_):
        options = dict(title=title, description=description, meta=meta)
        if callable(name_or_fn):
            return self._prompt(name_or_fn, name=name, **options)
        name = name_or_fn if isinstance(name_or_fn, str) else name
        return lambda fn: self._prompt(fn, name=name, **options)

    def add_resource(self, resource, fn=None, **options):
        return CompatServer.add_resource(self, resource, fn, **options)

    def _read_result(self, contents):
        return ResourceResult([ResourceContent(c.content, c.mime_type) for c in contents])

    def run(self, transport=None, show_banner=None, **options):
        CompatServer.run(self, transport, **options)

    async def run_async(self, transport=None, show_banner=None, **options):
        await CompatServer.run_async(self, transport, **options)


class MCPServer(CompatServer):
    """A `Server` with the conventions of the official Python SDK's `MCPServer`
    (mcp 2.x)."""

    _conv_class = _compat.SDKConventions
    _context = SDKContext
    _default_version = ""

    def __init__(self, name=None, title=None, description=None, instructions=None, website_url=None,
                 icons=None, version=None, *, lifespan=None, host=None, port=None,
                 streamable_http_path=None, tools=None, **options):
        options.update(description=description, website_url=website_url)
        self._setup(name, version if version is not None else _default_version(self._default_version),
                    instructions, title, lifespan, options, host=host, port=port, path=streamable_http_path)
        for fn in tools or ():
            self.add_tool(fn)

    def tool(self, name=None, title=None, description=None, annotations=None, icons=None, meta=None,
             structured_output=None):
        if callable(name):
            raise TypeError("The @tool decorator was used incorrectly. Did you forget to call it? "
                            "Use @tool() instead of @tool")
        return lambda fn: self._tool(fn, name=name, title=title, description=description,
                                     annotations=_annotations(annotations), meta=meta,
                                     structured_output=structured_output)

    def prompt(self, name=None, title=None, description=None, icons=None, meta=None):
        if callable(name):
            raise TypeError("The @prompt decorator was used incorrectly. Did you forget to call it? "
                            "Use @prompt() instead of @prompt")
        return lambda fn: self._prompt(fn, name=name, title=title, description=description, meta=meta)

    def run(self, transport="stdio", mount_path=None, **options):
        CompatServer.run(self, transport, **options)


class SDK1FastMCP(MCPServer):
    """`mcp.server.fastmcp.FastMCP` of the SDK's 1.x line: `MCPServer` with the
    older error conventions."""

    _conv_class = _compat.SDK1Conventions
    _default_version = __version__

    def __init__(self, name=None, instructions=None, website_url=None, icons=None, *, version=None,
                 lifespan=None, host=None, port=None, streamable_http_path=None, tools=None, **options):
        MCPServer.__init__(self, name, None, None, instructions, website_url, icons, version,
                           lifespan=lifespan, host=host, port=port,
                           streamable_http_path=streamable_http_path, tools=tools, **options)
