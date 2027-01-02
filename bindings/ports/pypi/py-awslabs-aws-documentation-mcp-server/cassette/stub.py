"""A stand-in for the three AWS hosts the documentation server calls: docs.aws.amazon.com (pages),
proxy.search.docs.aws.com (search) and api.contentrecs.docs.aws.com (recommendations).

    python stub.py CERT KEY        answers from cassette.json only
    DOCS_RECORD=1 python stub.py CERT KEY
                                   also forwards what the cassette lacks to the real host and saves the answer

It is an HTTPS proxy: the server is started with HTTPS_PROXY pointing here (see run.py), sends
`CONNECT host:443`, and the stub answers the TLS session itself with CERT. So the server's own httpx
code runs unchanged, URL, headers, redirects and all; only the far end is a recording. The cassette
holds real answers of those hosts (status, content type, redirect target, body), keyed by method,
URL without the per-process `session` parameter, `Accept` header and request body. A request that is
not in the cassette gets status 502. A recorded redirect that carried the caller's `session` on is
stored with `{session}` in its place and replayed with the caller's own. Binds the first free port of 8900-8949 on 127.0.0.1 and prints
it. Standard library only.
"""

import base64
import json
import os
import socket
import socketserver
import ssl
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
CASSETTE = os.path.join(HERE, "cassette.json")
RECORD = bool(os.environ.get("DOCS_RECORD"))
HOSTS = ("docs.aws.amazon.com", "proxy.search.docs.aws.com", "api.contentrecs.docs.aws.com")
LOCK = threading.Lock()

try:
    with open(CASSETTE, encoding="utf-8") as fh:
        TAPE = json.load(fh)
except FileNotFoundError:
    TAPE = {}


def key_of(method, host, target, headers, body):
    """What identifies a request. `session` is a uuid4 the server draws at start; it selects nothing."""
    path, _, query = target.partition("?")
    pairs = [p for p in urllib.parse.parse_qsl(query, keep_blank_values=True) if p[0] != "session"]
    key = f"{method} https://{host}{path}"
    if pairs:
        key += "?" + urllib.parse.urlencode(pairs)
    key += " accept=" + headers.get("accept", "")
    if body:
        try:
            key += " body=" + json.dumps(json.loads(body), sort_keys=True, separators=(",", ":"), ensure_ascii=False)
        except ValueError:
            key += " body64=" + base64.b64encode(body).decode()
    return key


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None  # the server follows redirects itself, so each hop is recorded as it is


def fetch(method, host, target, headers, body):
    """Ask the real host (record mode only), through whatever proxy this machine uses."""
    passed = {k: v for k, v in headers.items() if k in ("accept", "content-type", "user-agent", "x-mcp-session-id")}
    passed["accept-encoding"] = "identity"
    request = urllib.request.Request(f"https://{host}{target}", body or None, passed, method=method)
    try:
        response = urllib.request.build_opener(NoRedirect).open(request, timeout=60)
    except urllib.error.HTTPError as error:
        response = error
    with response:
        raw = response.read()
        saved = {"status": response.status, "headers": {}}
        for name in ("content-type", "location"):
            if response.headers.get(name):
                saved["headers"][name] = response.headers[name]
    session = dict(urllib.parse.parse_qsl(target.partition("?")[2])).get("session")
    if session and "location" in saved["headers"]:  # a redirect carries the caller's session on
        saved["headers"]["location"] = saved["headers"]["location"].replace(session, "{session}")
    try:
        saved["body"] = raw.decode("utf-8")
    except UnicodeDecodeError:
        saved["body64"] = base64.b64encode(raw).decode()
    return saved


def answer(method, host, target, headers, body):
    key = key_of(method, host, target, headers, body)
    with LOCK:
        if key in TAPE:
            return TAPE[key]
        if not RECORD:
            return {"status": 502, "headers": {"content-type": "text/plain"}, "body": "not in the cassette: " + key[:500]}
        TAPE[key] = fetch(method, host, target, headers, body)
        with open(CASSETTE, "w", encoding="utf-8") as fh:
            json.dump(TAPE, fh, indent=1, sort_keys=True, ensure_ascii=False)
            fh.write("\n")
        return TAPE[key]


def read_head(stream):
    line = stream.readline(65536).decode("latin-1").strip()
    if not line:
        return None, None, {}
    method, target, _ = line.split(" ", 2)
    headers = {}
    while True:
        line = stream.readline(65536).decode("latin-1").strip()
        if not line:
            return method, target, headers
        name, _, value = line.partition(":")
        headers[name.strip().lower()] = value.strip()


class Handler(socketserver.BaseRequestHandler):
    def handle(self):
        stream = self.request.makefile("rb")
        method, target, _ = read_head(stream)
        host = (target or "").rpartition(":")[0]
        if method != "CONNECT" or host not in HOSTS:
            self.request.sendall(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            return
        self.request.sendall(b"HTTP/1.1 200 Connection established\r\n\r\n")
        try:
            tls = self.server.tls.wrap_socket(self.request, server_side=True)
        except (ssl.SSLError, OSError):
            return
        with tls:
            stream = tls.makefile("rb")
            method, target, headers = read_head(stream)
            if not method:
                return
            body = stream.read(int(headers.get("content-length") or 0))
            saved = answer(method, host, target, headers, body)
            payload = saved["body"].encode("utf-8") if "body" in saved else base64.b64decode(saved["body64"])
            head = [f"HTTP/1.1 {saved['status']} Recorded"]
            session = dict(urllib.parse.parse_qsl(target.partition("?")[2])).get("session", "")
            head += [f"{name}: {value.replace('{session}', session)}" for name, value in saved["headers"].items()]
            head += [f"Content-Length: {len(payload)}", "Connection: close", "", ""]
            tls.sendall("\r\n".join(head).encode("latin-1") + payload)


class Server(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True


def exit_with_parent():
    parent = os.getppid()
    while os.getppid() == parent:
        time.sleep(0.5)
    os._exit(0)


if __name__ == "__main__":
    server = None
    for port in range(8900, 8950):
        try:
            server = Server(("127.0.0.1", port), Handler)
            break
        except OSError:
            continue
    if server is None:
        sys.exit("no free port in 8900-8949")
    server.tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    server.tls.load_cert_chain(sys.argv[1], sys.argv[2])
    threading.Thread(target=exit_with_parent, daemon=True).start()
    print(port, flush=True)
    server.serve_forever()
