"""Only the names servers import for annotations."""

from typing import TypeVar

LifespanResultT = TypeVar("LifespanResultT", default=object)
RequestT = TypeVar("RequestT", default=object)

__all__ = ["LifespanResultT", "RequestT"]
