"""Starts a private Jupyter server for one replay run, then the MCP server.

usage: launch.py <port> <root-dir> <command> [args...]

The Jupyter server (token "fixture") serves <root-dir>, so every run starts
from the same notebooks, and it ends with this process. The command gets this
process's stdin and stdout. Used for the original and for the port alike.
"""

import ctypes
import os
import signal
import subprocess
import sys
import time
import urllib.request


def main():
    port, root, command = sys.argv[1], sys.argv[2], sys.argv[3:]
    libc = ctypes.CDLL(None)
    home = os.environ["HOME"]
    os.makedirs(home, exist_ok=True)
    log = open(os.path.join(home, f"jupyter-{port}.log"), "ab")
    jupyter = subprocess.Popen(
        [sys.executable, "-m", "jupyter_server", "--allow-root", "--no-browser", "--ip", "127.0.0.1",
         "--port", port, "--ServerApp.port_retries=0", "--IdentityProvider.token=fixture"],
        cwd=root, stdin=subprocess.DEVNULL, stdout=log, stderr=log,
        # PR_SET_PDEATHSIG: the Jupyter server ends if this process is killed.
        preexec_fn=lambda: libc.prctl(1, signal.SIGTERM))
    server = None

    def stop(*_):
        for child in (server, jupyter):
            if child is not None and child.poll() is None:
                child.terminate()
        for child in (server, jupyter):
            if child is not None:
                try:
                    child.wait(15)
                except subprocess.TimeoutExpired:
                    child.kill()

    signal.signal(signal.SIGTERM, lambda *_: (stop(), sys.exit(143)))
    try:
        for _ in range(120):
            if jupyter.poll() is not None:
                sys.exit(f"launch.py: the Jupyter server exited with {jupyter.returncode}; see {log.name}")
            try:
                urllib.request.urlopen(f"http://127.0.0.1:{port}/api/status?token=fixture", timeout=2).close()
                break
            except OSError:
                time.sleep(0.25)
        else:
            sys.exit("launch.py: the Jupyter server did not come up")
        server = subprocess.Popen(command)
        code = server.wait()
    finally:
        stop()
    sys.exit(code)


if __name__ == "__main__":
    main()
