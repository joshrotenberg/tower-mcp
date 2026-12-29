"""Black-box MCP transports: newline-delimited JSON-RPC over stdio, and streamable HTTP.

Both expose the same three calls: ``send(message)``, ``recv(timeout)`` and ``close()``.
Everything the server emits ends up on one queue, in arrival order.
"""

import http.client
import json
import os
import queue
import signal
import socket
import subprocess
import threading
import time
import urllib.parse


class ServerExited(Exception):
    pass


class Timeout(Exception):
    pass


_EOF = object()


def _spawn(command, args, env, cwd, stderr_file, stdio):
    return subprocess.Popen(
        [command, *args],
        stdin=subprocess.PIPE if stdio else subprocess.DEVNULL,
        stdout=subprocess.PIPE if stdio else stderr_file,
        stderr=stderr_file,
        env=env,
        cwd=cwd,
        start_new_session=True,  # own process group, so close() reaps children too
    )


def _stop(proc):
    if proc is None or proc.poll() is not None:
        return
    for sig, wait in ((signal.SIGTERM, 3), (signal.SIGKILL, 3)):
        try:
            os.killpg(proc.pid, sig)
        except (ProcessLookupError, PermissionError):
            pass
        try:
            proc.wait(wait)
            return
        except subprocess.TimeoutExpired:
            continue


class StdioTransport:
    def __init__(self, command, args, env, cwd, stderr_path):
        self._stderr = open(stderr_path, "ab")
        self.proc = _spawn(command, args, env, cwd, self._stderr, stdio=True)
        self._q = queue.Queue()
        self._lock = threading.Lock()
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for raw in self.proc.stdout:
            line = raw.strip()
            if not line:
                continue
            try:
                msg = json.loads(line)
            except ValueError:
                # Servers that print to stdout break the protocol; keep the evidence.
                self._stderr.write(b"[stdout-noise] " + raw)
                self._stderr.flush()
                continue
            for item in msg if isinstance(msg, list) else [msg]:
                self._q.put(item)
        self._q.put(_EOF)

    def send(self, message):
        data = (json.dumps(message, separators=(",", ":"), ensure_ascii=False) + "\n").encode()
        try:
            with self._lock:
                self.proc.stdin.write(data)
                self.proc.stdin.flush()
        except (BrokenPipeError, OSError, ValueError) as exc:
            raise ServerExited(f"server stdin closed: {exc}") from None

    def recv(self, timeout):
        try:
            item = self._q.get(timeout=max(timeout, 0))
        except queue.Empty:
            raise Timeout() from None
        if item is _EOF:
            self._q.put(_EOF)
            raise ServerExited(f"server closed stdout (exit code {self.proc.poll()})")
        return item

    def close(self):
        try:
            self.proc.stdin.close()
        except OSError:
            pass
        try:
            self.proc.wait(2)
        except subprocess.TimeoutExpired:
            _stop(self.proc)
        try:
            self.proc.stdout.close()
        except OSError:
            pass
        self._stderr.close()


class HttpTransport:
    """Streamable HTTP client. Each JSON-RPC request is one POST; the reply is JSON or an SSE stream."""

    def __init__(self, url, command=None, args=(), env=None, cwd=None, stderr_path=None,
                 ready_timeout=30.0, headers=None):
        self.url = urllib.parse.urlsplit(url)
        self._extra_headers = dict(headers or {})
        self._q = queue.Queue()
        self._state_lock = threading.Lock()
        self._session_id = None
        self.protocol_version = None
        self._stderr = open(stderr_path, "ab") if stderr_path else None
        self.proc = None
        if command:
            self.proc = _spawn(command, list(args), env, cwd, self._stderr, stdio=False)
            self._wait_ready(ready_timeout)

    def _wait_ready(self, ready_timeout):
        deadline = time.monotonic() + ready_timeout
        port = self.url.port or (443 if self.url.scheme == "https" else 80)
        while time.monotonic() < deadline:
            if self.proc.poll() is not None:
                raise ServerExited(f"server exited with code {self.proc.returncode} before listening")
            try:
                socket.create_connection((self.url.hostname, port), timeout=0.5).close()
                return
            except OSError:
                time.sleep(0.05)
        _stop(self.proc)
        raise ServerExited(f"server did not listen on {self.url.hostname}:{port} within {ready_timeout}s")

    def _connect(self, timeout):
        cls = http.client.HTTPSConnection if self.url.scheme == "https" else http.client.HTTPConnection
        return cls(self.url.hostname, self.url.port, timeout=timeout)

    def _headers(self):
        headers = {
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
            **self._extra_headers,
        }
        with self._state_lock:
            if self._session_id:
                headers["Mcp-Session-Id"] = self._session_id
            if self.protocol_version:
                headers["MCP-Protocol-Version"] = self.protocol_version
        return headers

    def _path(self):
        return (self.url.path or "/") + (f"?{self.url.query}" if self.url.query else "")

    def _post(self, message, expects_reply):
        request_id = message.get("id")
        try:
            conn = self._connect(timeout=600)
            conn.request("POST", self._path(), json.dumps(message, ensure_ascii=False).encode(), self._headers())
            resp = conn.getresponse()
            session_id = resp.getheader("Mcp-Session-Id")
            if session_id:
                with self._state_lock:
                    self._session_id = session_id
            ctype = (resp.getheader("Content-Type") or "").split(";")[0].strip().lower()
            if ctype == "text/event-stream":
                self._read_sse(resp)
            else:
                body = resp.read()
                parsed = None
                if body.strip():
                    try:
                        parsed = json.loads(body)
                    except ValueError:
                        parsed = None
                if parsed is not None:
                    for item in parsed if isinstance(parsed, list) else [parsed]:
                        self._q.put(item)
                elif expects_reply:
                    # A bare HTTP failure still has to surface as an answer to this request.
                    self._q.put({"jsonrpc": "2.0", "id": request_id, "error": {
                        "code": -32000,
                        "message": f"HTTP {resp.status} without a JSON-RPC body",
                        "data": {"httpStatus": resp.status, "body": body.decode("utf-8", "replace")[:2000]},
                    }})
            conn.close()
        except (OSError, http.client.HTTPException) as exc:
            if expects_reply:
                self._q.put({"jsonrpc": "2.0", "id": request_id, "error": {
                    "code": -32000, "message": f"HTTP transport failure: {type(exc).__name__}: {exc}"}})

    def _read_sse(self, resp):
        data = []
        for raw in resp:
            line = raw.decode("utf-8").rstrip("\r\n")
            if line.startswith("data:"):
                data.append(line[5:].lstrip(" "))
            elif line == "" and data:
                payload, data = "\n".join(data), []
                if not payload.strip():
                    continue  # priming events carry an id and empty data
                try:
                    msg = json.loads(payload)
                except ValueError:
                    continue
                for item in msg if isinstance(msg, list) else [msg]:
                    self._q.put(item)

    def send(self, message):
        expects_reply = "method" in message and "id" in message
        if expects_reply:
            threading.Thread(target=self._post, args=(message, True), daemon=True).start()
        else:
            self._post(message, False)

    def recv(self, timeout):
        try:
            return self._q.get(timeout=max(timeout, 0))
        except queue.Empty:
            if self.proc is not None and self.proc.poll() is not None:
                raise ServerExited(f"server exited with code {self.proc.returncode}") from None
            raise Timeout() from None

    def close(self):
        if self._session_id:
            try:
                conn = self._connect(timeout=3)
                conn.request("DELETE", self._path(), headers=self._headers())
                conn.getresponse().read()
                conn.close()
            except (OSError, http.client.HTTPException):
                pass
        _stop(self.proc)
        if self._stderr:
            self._stderr.close()
