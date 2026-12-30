"""Only the names servers import for annotations."""

from typing import TypeVar

# A TypeVar default needs Python 3.13; the package supports 3.10 and later,
# and these names are only ever used in annotations.
LifespanResultT = TypeVar("LifespanResultT")
RequestT = TypeVar("RequestT")

__all__ = ["LifespanResultT", "RequestT"]
