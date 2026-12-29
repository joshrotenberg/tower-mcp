import os
import sys

# `replay.py` (the script) sits next to the package files; make `import replay` mean the package.
_PORTS = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
if _PORTS not in sys.path[:1]:
    sys.path.insert(0, _PORTS)
