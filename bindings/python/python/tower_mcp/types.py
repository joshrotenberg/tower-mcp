"""Content and result types by the names `mcp.types` uses, for servers that
build their results by hand."""

from ._frameworks import (TextContent, ImageContent, AudioContent, EmbeddedResource, ResourceLink,
                          CallToolResult, ToolAnnotations, PromptMessage, TextResourceContents,
                          BlobResourceContents, Implementation)

# JSON-RPC error codes, as `mcp.types` names them.
PARSE_ERROR, INVALID_REQUEST, METHOD_NOT_FOUND, INVALID_PARAMS, INTERNAL_ERROR = -32700, -32600, -32601, -32602, -32603

__all__ = ["TextContent", "ImageContent", "AudioContent", "EmbeddedResource", "ResourceLink",
           "CallToolResult", "ToolAnnotations", "PromptMessage", "TextResourceContents", "BlobResourceContents", "Implementation",
           "PARSE_ERROR", "INVALID_REQUEST", "METHOD_NOT_FOUND", "INVALID_PARAMS", "INTERNAL_ERROR"]


def __getattr__(name):
    # Looked up on demand so that importing this module stays light.
    if name in ("Icon", "CallToolRequestParams", "ReadResourceRequestParams", "GetPromptRequestParams",
                "InitializeRequest"):
        from .fastmcp import _ext
        return getattr(_ext, name)
    if name == "Implementation":
        from . import _frameworks
        return _frameworks.Implementation
    if name in _SDK_MODELS:
        # pydantic models, for servers that build these by hand (mcp 2.x).
        from . import _sdk_types
        return getattr(_sdk_types, name)
    raise AttributeError(f"module {__name__!r} has no attribute {name!r}")


_SDK_MODELS = frozenset((
    "Annotations", "RequestParams", "Result", "EmptyResult", "PaginatedRequestParams", "PaginatedResult",
    "SetLevelRequestParams", "SubscribeRequestParams", "UnsubscribeRequestParams", "Task",
    "GetTaskRequestParams", "GetTaskPayloadRequestParams", "CancelTaskRequestParams", "GetTaskResult",
    "CancelTaskResult", "CreateTaskResult", "ListTasksResult", "TaskStatusNotificationParams",
    "TaskStatusNotification", "ListResourcesResult", "ListResourceTemplatesResult", "ListPromptsResult",
    "ReadResourceResult"))
