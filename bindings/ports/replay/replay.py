#!/usr/bin/env python3
"""Entry point: `bindings/ports/replay/replay.py <command> ...` (same as `python -m replay`)."""

import os
import sys

_HERE = os.path.dirname(os.path.abspath(__file__))
# This file shares its name with the package directory it lives in; make `replay` mean the package.
sys.path[:] = [p for p in sys.path if os.path.abspath(p or os.getcwd()) != _HERE]
sys.path.insert(0, os.path.dirname(_HERE))
sys.modules.pop("replay", None)

from replay.cli import main  # noqa: E402

if __name__ == "__main__":
    sys.exit(main())
