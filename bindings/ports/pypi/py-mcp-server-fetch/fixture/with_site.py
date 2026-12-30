"""Serve a directory on 127.0.0.1:<port>, then run a command in this process.

    python with_site.py <port> <directory> <command> [arguments...]

The recording needs pages to fetch that are the same every time, so the server
under test is started behind this: a static site from the fixture, answered by
the standard library. This process binds the port (waiting for a previous run
to let go of it) and hands the listening socket to the site, so the site is
reachable before the command starts. The site is a child that leaves when the
command's process does. Used the same way for the original and
for the port.
"""
import functools
import http.server
import os
import socket
import subprocess
import sys
import threading
import time


class Quiet(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass


def serve(fd, directory, parent):
    server = http.server.ThreadingHTTPServer(
        ("127.0.0.1", 0), functools.partial(Quiet, directory=directory), bind_and_activate=False)
    server.socket.close()
    server.socket = socket.socket(fileno=fd)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    # Leave when the command does, however it ends.
    while os.getppid() == parent:
        time.sleep(0.1)


def main():
    port, directory, command = int(sys.argv[1]), sys.argv[2], sys.argv[3:]
    listener = socket.socket()
    listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    deadline = time.monotonic() + 20
    while True:
        try:
            listener.bind(("127.0.0.1", port))
            break
        except OSError:
            if time.monotonic() > deadline:
                sys.exit(f"with_site: 127.0.0.1:{port} is in use")
            time.sleep(0.1)
    listener.listen(64)
    listener.set_inheritable(True)
    subprocess.Popen([sys.executable, __file__, "--serve", str(listener.fileno()), directory, str(os.getpid())],
                     pass_fds=[listener.fileno()], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)
    listener.close()
    os.execvp(command[0], command)


if __name__ == "__main__":
    if sys.argv[1] == "--serve":
        serve(int(sys.argv[2]), sys.argv[3], int(sys.argv[4]))
    else:
        main()
