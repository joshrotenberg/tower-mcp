"""`mcp.types` by the names servers use; see `tower_mcp.types`."""

from ..types import *  # noqa: F401,F403
from ..types import (__all__ as _names, AudioContent, EmbeddedResource, ImageContent, ResourceLink, TextContent)

ContentBlock = TextContent | ImageContent | AudioContent | ResourceLink | EmbeddedResource


class Tool:
    """`mcp.types.Tool`: a tool as `tools/list` describes it."""

    def __init__(self, name, inputSchema=None, description=None, title=None, outputSchema=None,
                 annotations=None, icons=None, _meta=None, meta=None):
        self.name, self.title, self.description = name, title, description
        self.inputSchema, self.outputSchema = inputSchema or {"type": "object"}, outputSchema
        self.annotations, self.icons, self.meta = annotations, icons, _meta if _meta is not None else meta


__all__ = [*_names, "ContentBlock", "Tool"]
