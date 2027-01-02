"""`Server` subclasses that keep the conventions of FastMCP and of the official
Python SDK, so a server written for one of them runs on this engine after
changing its imports. The public names are in `tower_mcp.fastmcp` and
`tower_mcp.mcpserver`."""

import sys

from . import (Audio, Context, Image, McpError, Server, ToolError, _b64, _DONE, _is_async, _sample_params)
from . import _compat
from ._compat import _MISSING, installed_version

__version__ = "0.1.0"


def _default_version(fallback, dist=None):
    """The version a server reports when its author gave none. FastMCP and the
    SDK's 1.x line report their own package version there, so a server moved
    over with that package still installed keeps reporting it; `version=` in
    the constructor, or `TOWER_MCP_SERVER_VERSION`, says it outright."""
    os = sys.modules.get("os")
    return (os.environ.get("TOWER_MCP_SERVER_VERSION") if os is not None else None) \
        or (dist and installed_version(dist)) or fallback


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


class _Registered:
    """What `Tool.from_function` / `Prompt.from_function` return: the function
    and its options, for `add_tool` / `add_prompt`."""

    def __init__(self, fn, name=None, **options):
        self.fn, self.name = fn, name or getattr(fn, "__name__", None)
        self._options = {k: v for k, v in options.items() if v is not None}

    @classmethod
    def from_function(cls, fn, name=None, **options):
        return cls(fn, name, **options)


class Tool(_Registered):
    """`fastmcp.tools.Tool`, as far as `Tool.from_function(fn, ...)` and
    `Tool.from_tool(remote_tool, ...)` for a tool of a remote server."""

    _remote = None

    @classmethod
    def from_tool(cls, tool, name=None, description=None, title=None, annotations=None, meta=None,
                  transform_fn=None, **unsupported):
        if not hasattr(tool, "run") or not hasattr(tool, "parameters"):
            raise TypeError("Tool.from_tool() takes a tool of a remote server (see FastMCP.as_proxy)")
        if transform_fn is not None or any(v is not None for v in unsupported.values()):
            raise NotImplementedError("Tool.from_tool() takes name, description, title, annotations and meta")
        made = cls(tool.run, name or tool.name)
        made._remote = tool
        made.description = description if description is not None else tool.description
        made.title = title if title is not None else tool.title
        made.annotations = annotations if annotations is not None else tool.annotations
        made.meta = meta if meta is not None else tool.meta
        made.parameters, made.output_schema = tool.parameters, tool.output_schema
        return made

    def _proxy_registration(self, conv):
        """Spec and handler of a tool that forwards to the remote server and
        answers with what it answered."""
        name, remote = self.name, self._remote
        schema = remote.parameters
        known = frozenset(schema.get("properties") or {})
        schema = {**schema, "type": "object", "properties": schema.get("properties") or {},
                  "required": schema.get("required") or [], "additionalProperties": False}

        async def run(args):
            try:
                result = await remote.run(args)
            except Exception as e:
                raise ToolError(conv.tool_error(name, e)) from e
            if result.get("isError"):
                first = (result.get("content") or [{}])[0]
                raise ToolError(first.get("text") if isinstance(first, dict) and first.get("type") == "text"
                                else "Tool call failed")
            return _compat._Raw({k: v for k, v in result.items()
                                 if k in ("content", "structuredContent", "_meta")})

        def call(args, ctx=None):
            extra = [k for k in args if k not in known]
            if extra:
                raise ToolError(conv.tool_error(
                    name, TypeError("Got unexpected keyword argument(s): " + ", ".join(extra))))
            return run(args)

        spec = {"name": name, "title": conv.title(name, self.title, self.annotations),
                "description": self.description, "inputSchema": schema, "outputSchema": self.output_schema,
                "annotations": self.annotations, "meta": self.meta, "rpcErrors": True,
                "skipInputValidation": True, "skipOutputValidation": True if self.output_schema else None}
        return spec, (call, True, True, None, False, _compat.FLAG_NO_CTX)


class Prompt(_Registered):
    """`fastmcp.prompts.Prompt`, as far as `Prompt.from_function(fn, ...)`."""


class _Settings:
    """`fastmcp.settings`: the values servers read; anything else is None and
    anything may be set."""

    sse_path, message_path, streamable_http_path, debug = "/sse", "/messages/", "/mcp", False
    host, port, log_level = "127.0.0.1", 8000, "INFO"

    def __getattr__(self, name):
        if name.startswith("__"):
            raise AttributeError(name)
        return None


settings = _Settings()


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
        if "mime_type" in kwargs:
            # mcp 2.x spells the fields in snake_case.
            kwargs.setdefault("mimeType", kwargs.pop("mime_type"))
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

    def model_dump(self, *, by_alias=True, **_):
        """The block as a dict, as code written for the `mcp.types` models asks for it."""
        out = _content(self)
        if not by_alias:
            out = {("mime_type" if k == "mimeType" else "meta" if k == "_meta" else k): v for k, v in out.items()}
        return out

    members = {"__init__": __init__, "_content": _content, "model_dump": model_dump}
    if "mimeType" in fields:
        members["mime_type"] = property(lambda self: self.mimeType)
    return type(name, (), members)


TextContent = _block_class("TextContent", "text", ("text",))
ImageContent = _block_class("ImageContent", "image", ("data", "mimeType"))
AudioContent = _block_class("AudioContent", "audio", ("data", "mimeType"))
EmbeddedResource = _block_class("EmbeddedResource", "resource", ("resource",))
ResourceLink = _block_class("ResourceLink", "resource_link", ("uri", "name", "description", "mimeType", "title"))


class Implementation:
    """`mcp.types.Implementation`: a client's or server's name and version."""

    def __init__(self, name, version="", title=None, **extra):
        self.name, self.version, self.title = name, version, title
        self.__dict__.update(extra)


class ToolAnnotations(dict):
    """Tool annotations by keyword (``readOnlyHint=True``...)."""

    def __init__(self, **kwargs):
        # mcp 2.x spells the fields in snake_case (``read_only_hint=True``).
        from . import _camel
        super().__init__({_camel(k): v for k, v in kwargs.items() if v is not None})

    def __getattr__(self, name):
        from . import _camel
        return self.get(_camel(name))


class _ResourceContents(dict):
    """`mcp.types.TextResourceContents` / `BlobResourceContents` by keyword, in either spelling."""

    def __init__(self, **kwargs):
        from . import _camel
        super().__init__({("_meta" if k == "meta" else _camel(k)): v for k, v in kwargs.items() if v is not None})

    def __getattr__(self, name):
        if name.startswith("__"):
            raise AttributeError(name)
        from . import _camel
        return self.get(_camel(name))


class TextResourceContents(_ResourceContents):
    pass


class BlobResourceContents(_ResourceContents):
    pass


class _ArgMetadata:
    """`Tool.fn_metadata` of mcp 2.x, as far as `arg_model`: read it for the
    pydantic model of the tool's arguments, assign one to validate calls with it."""

    def __init__(self, call, name, spec):
        self._call, self._name, self._spec, self._model = call, name, spec, None

    @property
    def arg_model(self):
        if self._model is None:
            # Named after the function, as the SDK's is (`@tool(name=...)` can make that differ).
            self._model = _compat.argument_model(
                self._call.arguments, getattr(self._call, "function_name", None) or self._name,
                _sdk2_release() > (2, 3))
        return self._model

    @arg_model.setter
    def arg_model(self, model):
        self._model = model
        self._call.revalidate(_compat.model_validator(model, self._call.arguments))

    @property
    def output_schema(self):
        return self._spec.get("outputSchema")


class _ManagedTool:
    """`mcp.server.mcpserver.tools.Tool`, as far as servers reach into it.
    `parameters` and `output_schema` are the listed schemas themselves, so a
    change made before the server starts is what clients see."""

    def __init__(self, entry):
        spec, handler, fn = entry
        self._entry, self._spec, self.fn, self.name = entry, spec, fn, spec["name"]
        self.fn_metadata = _ArgMetadata(handler[0], self.name, spec)
        self.is_async = _compat._is_async(fn)

    title = property(lambda self: self._spec.get("title"))
    description = property(lambda self: self._spec.get("description"))
    parameters = property(lambda self: self._spec.get("inputSchema"))
    output_schema = property(lambda self: self._spec.get("outputSchema"))
    annotations = property(lambda self: self._spec.get("annotations"))
    meta = property(lambda self: self._spec.get("meta"))

    def run(self, arguments, context, convert_result=False):
        from . import _sdk
        return _sdk.run_registered(self, self._entry[1][0], arguments, context)


class _ToolManager:
    """`MCPServer._tool_manager`: the tools by name in `_tools`, as in the SDK.
    A server may read them, take some out, or put in `Tool` objects it built
    itself, until the server starts."""

    def __init__(self, server):
        self._server, self._dict, self._seen = server, {}, set()

    def _merge(self):
        # Tools registered since the last look join the dict once; one the
        # server took out of the dict stays out.
        for entry in self._server._tools:
            if id(entry[0]) not in self._seen and hasattr(entry[1][0], "revalidate"):
                self._seen.add(id(entry[0]))
                self._dict[entry[0]["name"]] = _ManagedTool(entry)
        return self._dict

    @property
    def _tools(self):
        return self._merge()

    @_tools.setter
    def _tools(self, tools):
        self._merge()
        self._dict = tools

    def list_tools(self):
        return list(self._merge().values())

    def get_tool(self, name):
        return self._merge().get(name)

    def _hooked(self):
        return _overrides(self._server, "call_tool") or any(
            "intercept_tool_call" in vars(cls) for e in self._server._extensions
            for cls in type(e).__mro__ if not cls.__module__.startswith("tower_mcp."))

    def _sync(self):
        """Before the server starts: make the engine's table what `_tools`
        holds, and send calls through `call_tool` if a subclass overrides it."""
        server, hooked = self._server, self._hooked()
        tools = self._merge()
        table = {id(entry[0]): entry for entry in server._tools}
        managed = {id(t._spec) for t in tools.values() if isinstance(t, _ManagedTool)}
        if not hooked and len(managed) == len(tools) == len(table) and managed == set(table):
            return
        from . import _sdk
        entries = []
        for tool in tools.values():
            if not isinstance(tool, _ManagedTool):
                entries.append(_sdk.tool_entry(server, tool))
            elif id(tool._spec) in table:
                spec, handler, fn = tool._entry
                if hooked:
                    handler = _sdk.through_call_tool(server, tool.name, handler[5])
                entries.append((spec, handler, fn))
        # Tools the manager never held (mounted ones) are kept as they are.
        entries.extend(entry for entry in server._tools if not hasattr(entry[1][0], "revalidate"))
        server._tools[:] = entries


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


class ResourceNotFoundError(ResourceError):
    """mcp 2.x: the resource does not exist (answered with `-32602`)."""


class UnexpectedToolError(ToolError):
    """mcp 2.x: a tool failed with something it did not raise on purpose. The
    text is only `Error executing tool <name>`; `__cause__` is what was raised."""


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

    def __class_getitem__(cls, item):
        # `Context[LifespanContextT, RequestT]` in an annotation.
        return cls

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
# Middleware of the SDK's `MCPServer` (mcp 2.x)
# ---------------------------------------------------------------------------

class _Subscriptable(type):
    def __getitem__(cls, item):
        return cls


class ServerRequestContext(metaclass=_Subscriptable):
    """What a middleware is given: the method and the raw params of one request."""

    __slots__ = ("method", "params", "_ctx")

    def __init__(self, method, params, ctx=None):
        self.method, self.params, self._ctx = method, params, ctx

    @property
    def request_id(self):
        return None if self._ctx is None else self._ctx.request_id

    @property
    def session(self):
        return None if self._ctx is None else self._ctx.session


class ServerMiddleware(metaclass=_Subscriptable):
    """Annotation only: ``async def middleware(ctx, call_next)``."""


CallNext = HandlerResult = object


def _chain(server, last):
    step = last
    for middleware in reversed(server.middleware):
        step = (lambda middleware, following: lambda request: middleware(request, following))(middleware, step)
    return step


def _through_middleware(server, method, params, handler):
    """The handler tuple that runs `handler` inside the server's middleware."""
    call, is_async = handler[0], handler[1]

    async def wrapped(args, ctx=None):
        async def last(request):
            if is_async:
                return await call(args, ctx)
            # The SDK runs a plain function on a worker thread, too.
            import asyncio
            return await asyncio.get_running_loop().run_in_executor(None, call, args, ctx)
        return await _chain(server, last)(ServerRequestContext(method, params(args), ctx))

    return (wrapped, True, handler[2], handler[3], False, *handler[5:])


def _install_middleware(server):
    """Run every tool, prompt and resource registered so far inside `server.middleware`.

    The engine answers a request for a name it does not know without calling
    Python, so the middleware is asked once, here, what it does with a tool
    name no tool has: if it raises a JSON-RPC error with code -32602, the
    engine's own -32602 answer is kept for unknown tools (see
    `unknownToolResult`). Other methods (the lists, `ping`...) do not pass
    through the middleware.
    """
    for table, method, params in (
            (server._tools, "tools/call", None),
            (server._prompts, "prompts/get", None),
            (server._resources, "resources/read", lambda args: {"uri": args.get("uri")}),
            (server._templates, "resources/read", lambda args: {"uri": args.get("uri")})):
        for i, (spec, handler, fn) in enumerate(table):
            if getattr(handler[0], "_tm_middleware", False):
                continue
            named = params or (lambda args, name=spec["name"]: {"name": name, "arguments": args})
            wrapped = _through_middleware(server, method, named, handler)
            wrapped[0]._tm_middleware = True
            table[i] = (spec, wrapped, fn)

    reached = []

    async def last(request):
        reached.append(request)

    probe = _chain(server, last)(ServerRequestContext("tools/call", {"name": "\0no such tool", "arguments": {}}))
    try:
        probe.send(None)
    except StopIteration:
        return
    except McpError as e:
        if e.code == -32602 and not reached:
            server._options["unknown_tool_result"] = None
        return
    except Exception:
        return
    probe.close()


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
    middleware = ()
    _engine_options = ("request_state_key", "list_ttl_ms", "read_ttl_ms", "page_size", "dynamic",
                       "extensions", "description", "website_url", "stdio_client_requests", "logging",
                       "stdio_ordered_dispatch")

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
        if getattr(fn, "_remote", None) is not None:
            spec, handler = fn._proxy_registration(self._conv)
            self._add(0, self._tools, spec, handler, target)
            return fn
        if isinstance(fn, _Registered):
            name, options = name or fn.name, {**fn._options, **options}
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
        if isinstance(fn, _Registered):
            name, options = name or fn.name, {**fn._options, **options}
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
                moved = {**spec, "name": name}
                if spec.get("title") and spec["title"] == self._conv.title(spec["name"], None, None):
                    # A title made from the name follows the namespaced name.
                    moved["title"] = self._conv.title(name, None, None)
                tags = getattr(child, "_tags", {}).get(spec["name"])
                if tags is not None and hasattr(self, "_tags"):
                    self._tags[name] = tags
                self._add(0, self._tools, moved, handler, fn)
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
        return self._lifespan is not None or bool(self.middleware) or Server._needs_loop(self)

    def _options_for(self, transport, options):
        http = dict(self._http)
        for key in ("host", "port", "path"):
            if options.get(key) is not None:
                http[key] = options[key]
        if options.get("streamable_http_path"):
            http["path"] = options["streamable_http_path"]
        # The engine's own HTTP options, as `Server.run()` takes them: `run(auth=...)` must not be dropped.
        for key in ("auth", "sampling", "protocol_versions", "response_headers", "allowed_hosts",
                    "allowed_origins", "session_ttl_secs", "max_sessions", "max_body_size",
                    "disable_host_validation", "disable_origin_validation"):
            if options.get(key) is not None:
                http[key] = options[key]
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
        if self.middleware:
            _install_middleware(self)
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
        self._setup(name, str(version) if version is not None else _default_version(__version__, "fastmcp"),
                    instructions, title, lifespan, options, host=host, port=port)
        if mask_error_details:
            self._conv.mask_errors = True
        # Middleware, transforms and tags are applied to the handler tables
        # when the server starts (`fastmcp._ext.prepare`).
        self._middleware, self._transforms, self._tags = list(options.pop("middleware", None) or ()), [], {}
        self._prepared, self._runners, self._providers = False, None, []
        if options.get("icons"):
            self._options["icons"] = [{k: v for k, v in _compat.to_plain(i).items() if v is not None}
                                      if not isinstance(i, dict) else i for i in options.pop("icons")]
        for fn in tools or ():
            self.add_tool(fn)

    def tool(self, name_or_fn=None, *, name=None, title=None, description=None, tags=None,
             output_schema=_MISSING, annotations=None, meta=None, enabled=None, exclude_args=None, **_):
        """`@mcp.tool`, `@mcp.tool()`, `@mcp.tool("name")`, `mcp.tool(fn, name=...)`."""
        options = dict(title=title, description=description, annotations=annotations,
                       meta=meta, output_schema=output_schema)

        def register(fn, name):
            if tags:
                self._tags[name or getattr(fn, "__name__", None) or type(fn).__name__] = set(tags)
            return self._tool(fn, name=name, **options)
        if callable(name_or_fn):
            return register(name_or_fn, name)
        name = name_or_fn if isinstance(name_or_fn, str) else name
        return lambda fn: register(fn, name)

    def add_middleware(self, middleware):
        self._middleware.append(middleware)

    def add_transform(self, transform):
        self._transforms.append(transform)

    def add_provider(self, provider):
        """A source of skills (`fastmcp.skills.provider`), served as `skill://` resources."""
        self._providers.append(provider)

    @property
    def local_provider(self):
        """The server itself: its own tools, resources and prompts live on it."""
        return self

    async def call_tool(self, name, arguments=None, **_):
        from .fastmcp import _ext
        return await _ext.call_tool_by_name(self, name, arguments)

    async def get_tool(self, name, **_):
        """The tool as FastMCP describes it: `parameters` and `output_schema` are plain dicts."""
        from .fastmcp import _ext
        return _ext.tool_info(self, name)

    def start(self, transport=None, **options):
        self._collect_mounted()
        from .fastmcp import _ext
        _ext.prepare(self)
        return CompatServer.start(self, transport, **options)

    def prompt(self, name_or_fn=None, *, name=None, title=None, description=None, tags=None, meta=None, **_):
        options = dict(title=title, description=description, meta=meta)
        if callable(name_or_fn):
            return self._prompt(name_or_fn, name=name, **options)
        name = name_or_fn if isinstance(name_or_fn, str) else name
        return lambda fn: self._prompt(fn, name=name, **options)

    def add_resource(self, resource, fn=None, **options):
        if fn is None and hasattr(resource, "_register"):
            return resource._register(self)
        return CompatServer.add_resource(self, resource, fn, **options)

    def _read_result(self, contents):
        return ResourceResult([ResourceContent(c.content, c.mime_type) for c in contents])

    @classmethod
    def as_proxy(cls, backend, name=None, **_):
        """The tools of a remote server (`backend`: a `ProxyClient`, a `Client`
        or a URL), to pick from with `get_tool` and register with
        `Tool.from_tool` + `add_tool`. Not a server to run or mount."""
        from .fastmcp.server.proxy import Proxy, ProxyClient
        return Proxy(ProxyClient(backend) if isinstance(backend, str) else backend, name)

    def run(self, transport=None, show_banner=None, **options):
        CompatServer.run(self, transport, **options)

    async def run_async(self, transport=None, show_banner=None, **options):
        await CompatServer.run_async(self, transport, **options)


class FastMCP3(FastMCP):
    """`FastMCP` with the conventions of FastMCP 3.x (`tower_mcp.fastmcp.v3`)."""

    _conv_class = _compat.FastMCP3Conventions


class MCPServer(CompatServer):
    """A `Server` with the conventions of the official Python SDK's `MCPServer`
    (mcp 2.x)."""

    _conv_class = _compat.SDKConventions
    _context = SDKContext
    _default_version = ""

    def __init__(self, name=None, title=None, description=None, instructions=None, website_url=None,
                 icons=None, version=None, *, lifespan=None, host=None, port=None,
                 streamable_http_path=None, tools=None, **options):
        # `async def middleware(ctx, call_next)`, as in mcp 2.x; `server.middleware.append(...)` works too.
        self.middleware = list(options.pop("middleware", None) or [])
        options.update(description=description, website_url=website_url)
        extensions = options.get("extensions")
        self._extensions = ()
        if extensions is not None and not isinstance(extensions, dict):
            # `Extension` objects, as mcp 2.x takes them; the engine is given their settings.
            self._extensions, options["extensions"] = list(extensions), None
        if self._conv_class is _compat.SDKConventions and _sdk2_release() <= (2, 3):
            self._conv_class = _compat.SDK22Conventions if _sdk2_release() <= (2, 2) else _compat.SDK23Conventions
        self._setup(name, version if version is not None else _default_version(self._default_version),
                    instructions, title, lifespan, options, host=host, port=port, path=streamable_http_path)
        for fn in tools or ():
            self.add_tool(fn)
        self._tool_manager = _ToolManager(self)
        if self._extensions:
            from . import _sdk
            self._options["extensions"] = _sdk.install_extensions(self, self._extensions)

    @property
    def _lowlevel_server(self):
        low = self.__dict__.get("_low")
        if low is None:
            from . import _sdk
            low = self.__dict__["_low"] = _sdk.LowLevelServer(self)
        return low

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

    async def call_tool(self, name, arguments, context=None):
        """Call a tool by name, as `tools/call` does. A subclass that overrides
        this sees every call."""
        tool = self._tool_manager.get_tool(name)
        if tool is None:
            raise ToolError(f"Unknown tool: {name}")
        return await tool.run(arguments, context, convert_result=True)

    async def read_resource(self, uri, context=None):
        """Read a resource, as `resources/read` does. A subclass that overrides
        this sees every read."""
        pending = _PENDING.get()
        if pending is not None and pending[0] == ("read", str(uri)):
            _PENDING.set(None)
            return await pending[1]()
        return await self._read_resource(str(uri), context)

    async def get_prompt(self, name, arguments=None, context=None):
        """Render a prompt, as `prompts/get` does. A subclass that overrides
        this sees every request."""
        pending = _PENDING.get()
        if pending is not None and pending[0] == ("prompt", name):
            _PENDING.set(None)
            return await pending[1]()
        for spec, handler, _ in self._prompts:
            if spec["name"] == name:
                result = handler[0](dict(arguments or {}), context)
                if hasattr(result, "__await__"):
                    result = await result
                return _View(result.value) if isinstance(result, _compat._Raw) else result
        raise ValueError(f"Unknown prompt: {name}")

    def _needs_loop(self):
        return (self._tool_manager._hooked() or _overrides(self, "read_resource", "get_prompt")
                or CompatServer._needs_loop(self))

    def start(self, transport=None, **options):
        self._tool_manager._sync()
        if _overrides(self, "list_tools"):
            _listed_order(self)
        if _overrides(self, "read_resource"):
            for table in (self._resources, self._templates):
                table[:] = [(spec, _through_method(self, handler, "read"), fn) for spec, handler, fn in table]
        if _overrides(self, "get_prompt"):
            self._prompts[:] = [(spec, _through_method(self, handler, "prompt", spec["name"]), fn)
                                for spec, handler, fn in self._prompts]
        return CompatServer.start(self, transport, **options)


def _overrides(server, *names):
    """Whether the server's own class (not one of this package) defines one of the methods."""
    return any(not (getattr(getattr(type(server), name), "__module__", None) or "").startswith("tower_mcp.")
               for name in names)


class _Pending:
    """The engine's own handler for the request being served, for the base
    `read_resource` / `get_prompt` to run when a subclass calls `super()`."""

    def __init__(self):
        self._var = None

    def _get_var(self):
        if self._var is None:
            import contextvars
            self._var = contextvars.ContextVar("tower_mcp_pending", default=None)
        return self._var

    def get(self):
        return self._get_var().get()

    def set(self, value):
        self._get_var().set(value)


_PENDING = _Pending()


def _through_method(server, handler, kind, name=None):
    """The handler that answers `resources/read` or `prompts/get` with the
    server's own (overridden) method; the registered handler runs when that
    method reaches the base class."""
    if getattr(handler[0], "_tm_method", False):
        return handler
    call, is_async = handler[0], handler[1]

    async def wrapped(args, ctx=None):
        async def base():
            if is_async:
                return await call(args, ctx)
            import asyncio
            return await asyncio.get_running_loop().run_in_executor(None, call, args, ctx)
        key = args.get("uri") if kind == "read" else name
        _PENDING.set(((kind, key), base))
        try:
            if kind == "read":
                return await server.read_resource(key, ctx)
            return await server.get_prompt(name, args, ctx)
        except (McpError, ToolError):
            raise
        except Exception as exc:
            if kind == "read":
                raise server._conv.resource_error(key, exc) from exc
            if isinstance(server._conv, _compat.SDK22Conventions):
                raise server._conv.prompt_error(name, exc, False) from exc
            raise server._conv.prompt_error(name, exc) from exc
        finally:
            _PENDING.set(None)

    wrapped._tm_method = True
    return (wrapped, True, handler[2], handler[3], False, *handler[5:])


def _listed_order(server):
    """Put the tools in the order the server's own `list_tools` gives them
    (a subclass that sorts them, say), which is the order the engine lists."""
    listing = server.list_tools()
    try:
        listing.send(None)
    except StopIteration as done:
        names = [getattr(tool, "name", None) for tool in done.value or ()]
    else:
        # It waits for something: the registration order stays.
        listing.close()
        return
    position = {name: i for i, name in enumerate(names)}
    server._tools.sort(key=lambda entry: position.get(entry[0]["name"], len(position)))


class SDK1FastMCP(MCPServer):
    """`mcp.server.fastmcp.FastMCP` of the SDK's 1.x line: `MCPServer` with the
    older error conventions."""

    _conv_class = _compat.SDK1Conventions
    _default_version = __version__

    def __init__(self, name=None, instructions=None, website_url=None, icons=None, *, version=None,
                 lifespan=None, host=None, port=None, streamable_http_path=None, tools=None, **options):
        # 1.x reports the SDK's own version, so the version a port states says
        # which release's conventions its clients saw.
        if version is None:
            # An installed mcp 2.x is not what a 1.x server reported.
            installed = installed_version("mcp")
            version = _default_version(installed if _sdk1_release(installed) != (1, 999) else None)
        release = _sdk1_release(version)
        if release < (1, 10):
            self._conv_class = _compat.SDK1LegacyConventions
        MCPServer.__init__(self, name, None, None, instructions, website_url, icons, version,
                           lifespan=lifespan, host=host, port=port,
                           streamable_http_path=streamable_http_path, tools=tools, **options)
        if release < (1, 7):
            # Those releases answer `initialize` with 2024-11-05 whatever is asked.
            self._conv.engine = {**self._conv.engine, "handshakeVersions": ["2024-11-05"]}
        self.settings = _SDK1Settings(self._http)
        from . import _sdk1
        self._tool_manager = _sdk1.ToolManager1(self)

    def __class_getitem__(cls, item):
        return cls  # `FastMCP[LifespanResultT]` in annotations

    def get_context(self):
        from . import _sdk1
        return _sdk1.get_context()

    async def list_tools(self, **_):
        from . import _sdk1
        return [tool for tool in await MCPServer.list_tools(self) if tool.name != _sdk1.RAW_TOOL]

    def add_tool(self, fn, name=None, **options):
        entry = getattr(fn, "_entry", None)
        if entry is not None and name is None and not options:
            # A `Tool` another server registered (`FastMCP(tools=other._tool_manager.list_tools())`).
            self._add(0, self._tools, *entry)
            return fn
        return MCPServer.add_tool(self, fn, name, **options)

    def _needs_loop(self):
        from . import _sdk1
        return _sdk1.overrides(self, SDK1FastMCP) or MCPServer._needs_loop(self)

    def start(self, transport=None, **options):
        from . import _sdk1
        if _sdk1.overrides(self, SDK1FastMCP) and not any(s["name"] == _sdk1.RAW_TOOL for s, _, _ in self._tools):
            # A subclass that overrides `list_tools` or `call_tool` answers those requests itself.
            spec, handler = _sdk1.raw_handler(self, SDK1FastMCP)
            self._add(0, self._tools, spec, handler, None)
            self._options["raw_methods"] = {"tool": _sdk1.RAW_TOOL, "methods": ["tools/list", "tools/call"]}
        return MCPServer.start(self, transport, **options)

    def _options_for(self, transport, options):
        http = MCPServer._options_for(self, transport, options)
        # `mcp.settings.host = ...` before `run()`, as 1.x servers configure HTTP.
        for key, name in (("host", "host"), ("port", "port"), ("path", "streamable_http_path")):
            value = self.settings.__dict__.get(name)
            if value is not None and options.get(key) is None:
                http[key] = value
        security = self.settings.__dict__.get("transport_security")
        if security is not None and getattr(security, "enable_dns_rebinding_protection", True):
            # The SDK writes "name:*" for any port; the engine takes the bare name
            # for that and always accepts the loopback names.
            hosts = [h[:-2] if h.endswith(":*") else h for h in getattr(security, "allowed_hosts", None) or ()]
            if hosts:
                http.setdefault("allowed_hosts", hosts)
        return http

    async def run_sse_async(self, mount_path=None):
        self._transport("sse")


class _SDK1Settings:
    """`FastMCP.settings` of mcp 1.x: host, port and paths are read by `run()`;
    anything else can be set and reads as None until it is."""

    def __init__(self, http):
        self.host, self.port = http.get("host", "127.0.0.1"), http.get("port", 8000)
        self.streamable_http_path = http.get("path", "/mcp")
        self.sse_path, self.message_path, self.mount_path = "/sse", "/messages/", "/"
        self.debug, self.log_level, self.transport_security = False, "INFO", None

    def __getattr__(self, name):
        if name.startswith("__"):
            raise AttributeError(name)
        return None


class TransportSecuritySettings:
    """`mcp.server.transport_security.TransportSecuritySettings`: the Host and
    Origin allowlists of the HTTP transport."""

    def __init__(self, enable_dns_rebinding_protection=True, allowed_hosts=None, allowed_origins=None):
        self.enable_dns_rebinding_protection = enable_dns_rebinding_protection
        self.allowed_hosts, self.allowed_origins = list(allowed_hosts or []), list(allowed_origins or [])


def _sdk2_release():
    """(2, minor) of the mcp 2.x release whose conventions `MCPServer` keeps:
    the one `TOWER_MCP_SDK_VERSION` names, else the mcp 2.x that is installed
    next to this package (the release the server's clients saw until now),
    else the newest known."""
    os = sys.modules.get("os")
    for version in ((os.environ.get("TOWER_MCP_SDK_VERSION") if os is not None else None), installed_version("mcp")):
        parts = (version or "").split(".")
        if len(parts) >= 2 and parts[0] == "2" and parts[1].isdigit():
            return 2, int(parts[1])
    return 2, 999


def _sdk1_release(version):
    """(1, minor) of an mcp 1.x version string; anything else counts as the last 1.x."""
    parts = str(version or "").split(".")
    if len(parts) >= 2 and parts[0] == "1" and parts[1].isdigit():
        return 1, int(parts[1])
    return 1, 999
