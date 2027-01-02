"""A tiny module for the replay fixture."""

from pkg.shapes import Rectangle


def add(a, b):
    """Return the sum of a and b."""
    return a + b


def area_of(width, height):
    return Rectangle(width, height).area()


class Counter:
    """Counts upwards."""

    def __init__(self, start=0):
        self.value = start

    def increment(self, by=1):
        self.value = add(self.value, by)
        return self.value
