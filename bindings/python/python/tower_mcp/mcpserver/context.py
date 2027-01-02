"""The names of `mcp.server.context` that a middleware of `MCPServer` is written with."""

from .._frameworks import CallNext, HandlerResult, ServerMiddleware, ServerRequestContext

from .._frameworks import SDKContext as Context  # noqa: E402  (`mcp.server.mcpserver.context.Context`)

__all__ = ["CallNext", "HandlerResult", "ServerMiddleware", "ServerRequestContext", "Context",
           "LifespanContextT", "RequestT"]


def __getattr__(name):
    # The type variables `Context[LifespanContextT, RequestT]` is written with; typing is imported only for them.
    if name in ("LifespanContextT", "RequestT"):
        import typing
        return typing.TypeVar(name)
    raise AttributeError(name)
