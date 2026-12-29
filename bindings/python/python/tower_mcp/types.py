"""Content and result types by the names `mcp.types` uses, for servers that
build their results by hand."""

from ._frameworks import (TextContent, ImageContent, AudioContent, EmbeddedResource, ResourceLink,
                          CallToolResult, ToolAnnotations, PromptMessage)

__all__ = ["TextContent", "ImageContent", "AudioContent", "EmbeddedResource", "ResourceLink",
           "CallToolResult", "ToolAnnotations", "PromptMessage"]
