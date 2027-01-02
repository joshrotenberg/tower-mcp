"""Start the Knowledge stub on a free port, point KNOWLEDGE_MCP_ENDPOINT at it, then become the
server given on the command line. Used the same way for the original and for the port."""

import os
import socket
import subprocess
import sys
import time

with socket.socket() as probe:
    probe.bind(("127.0.0.1", 0))
    port = probe.getsockname()[1]
stub = os.path.join(os.path.dirname(os.path.abspath(__file__)), "stub.py")
subprocess.Popen([sys.executable, stub, str(port)], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)
for _ in range(100):
    try:
        socket.create_connection(("127.0.0.1", port), timeout=0.2).close()
        break
    except OSError:
        time.sleep(0.05)
os.environ["KNOWLEDGE_MCP_ENDPOINT"] = f"http://127.0.0.1:{port}"
for name in ("NO_PROXY", "no_proxy"):
    os.environ[name] = ",".join(filter(None, [os.environ.get(name), "127.0.0.1"]))
os.execv(sys.argv[1], sys.argv[1:])
