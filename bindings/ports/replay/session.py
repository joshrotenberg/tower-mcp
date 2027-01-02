"""Record a session against an original server, and replay it against a port."""

import copy
import datetime
import hashlib
import json
import os
import shutil
import subprocess
import tempfile
import time

from . import binding, synth
from .compare import (LIST_METHODS, RulesError, _unknown_tool_shape, compare, in_scope, load_rules,
                      map_strings, rewrite_dirs, skip_reason, unstable_entries, visit_path)
from .transport import HttpTransport, ServerExited, StdioTransport, Timeout

FORMAT_VERSION = 1
PROTOCOL_VERSIONS = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"]
CLIENT_INFO = {"name": "replay-harness", "version": "1.0.0"}
CLIENT_CAPABILITIES = {"roots": {"listChanged": False}, "sampling": {}, "elicitation": {}}
MAX_PAGES = 50
# One call that never answers is recorded as a timeout; this many in a row is a hung server.
MAX_SILENT_REQUESTS = 5


class HarnessError(Exception):
    pass


# ----------------------------------------------------------------------------- environment

class Sandbox:
    """A fresh copy of the fixture directory plus a private temp directory, removed on close."""

    def __init__(self, fixture, entry_path):
        self.root = os.path.realpath(tempfile.mkdtemp(prefix="replay-"))
        self.fixture = os.path.join(self.root, "fixture")
        self.tmp = os.path.join(self.root, "tmp")
        if fixture:
            if not os.path.isdir(fixture):
                raise HarnessError(f"--fixture {fixture!r} is not a directory")
            shutil.copytree(fixture, self.fixture, symlinks=True)
        else:
            os.mkdir(self.fixture)
        os.mkdir(self.tmp)
        self.entry_dir = os.path.dirname(os.path.abspath(entry_path)) if entry_path else os.getcwd()
        # Longest first, so the fixture is not rewritten as a prefix of something else.
        self.path_tokens = [(self.fixture, "${FIXTURE}"), (self.tmp, "${TMPDIR}")]

    def expand(self, value):
        """Replace ${FIXTURE}, ${TMPDIR} and ${ENTRY_DIR} in every string of a JSON value."""
        def fill(text):
            return (text.replace("${FIXTURE}", self.fixture).replace("${TMPDIR}", self.tmp)
                    .replace("${ENTRY_DIR}", self.entry_dir))
        return map_strings(value, fill, keys=True)

    def scrub(self, value):
        def fix(text):
            for real, token in self.path_tokens:
                text = text.replace(real, token)
            return text
        return map_strings(value, fix, keys=True)  # keys too: a result may be keyed by path

    def close(self):
        shutil.rmtree(self.root, ignore_errors=True)


def load_entry(path):
    with open(path, encoding="utf-8") as fh:
        entry = json.load(fh)
    if not isinstance(entry, dict) or not (entry.get("command") or entry.get("url")):
        raise HarnessError(f"{path}: a server entry needs \"command\" (stdio) or \"url\" (streamable HTTP)")
    unknown = set(entry) - {"command", "args", "env", "cwd", "url", "headers", "readyTimeoutSec",
                            "timeoutSec", "comment", "source", "prepare"}
    if unknown:
        raise HarnessError(f"{path}: unknown keys {sorted(unknown)}")
    prepare = entry.get("prepare")
    if prepare is not None and not (isinstance(prepare, list) and prepare and all(isinstance(a, str) for a in prepare)):
        raise HarnessError(f"{path}: \"prepare\" must be a command as a list of strings")
    return entry


_SECRET_NAME = ("TOKEN", "SECRET", "ACCESS_KEY", "PASSWORD", "PASSWD", "CREDENTIAL", "API_KEY", "APIKEY")
_SECRET_PREFIX = ("AWS_", "GH_", "GITHUB_", "CLOUDSDK_", "GOOGLE_", "AZURE_", "ANTHROPIC_", "CLAUDE_", "OPENAI_")
_KEEP = {"AWS_CA_BUNDLE"}


def scrubbed_environment():
    """The harness's environment without credentials.

    A server under test may echo its environment (a `get-env` tool does), and
    sessions are committed, so nothing that looks like a credential is passed
    on. An entry's own `env` is added afterwards and is not filtered.
    """
    env = {}
    for name, value in os.environ.items():
        upper = name.upper()
        if name not in _KEEP and (upper.startswith(_SECRET_PREFIX) or any(part in upper for part in _SECRET_NAME)):
            continue
        env[name] = value
    return env


MIN_SECRET_LENGTH = 12


def withheld_values(entry=None):
    """[(name, value)] of the variables `scrubbed_environment` withholds, for the check below.

    Left out: values shorter than MIN_SECRET_LENGTH (a flag, a port), and values the server is
    given anyway, inside a variable that is passed on or in the entry's own `env`.
    """
    passed = scrubbed_environment()
    given = [str(v) for v in passed.values()]
    given += [str(v) for v in ((entry or {}).get("env") or {}).values()]
    return sorted((name, value) for name, value in os.environ.items()
                  if name not in passed and len(value) >= MIN_SECRET_LENGTH
                  and not any(value in other for other in given))


def find_leaks(lines, secrets):
    """[(variable name, where)] for every withheld value that appears in the session lines."""
    leaks = []
    for line in lines:
        text = json.dumps(line, ensure_ascii=False)
        where = line.get("label") or line.get("type", "?")
        for name, value in secrets:
            # As written, and as it reads inside JSON text (escaped once) held in a string (twice).
            once = json.dumps(value, ensure_ascii=False)[1:-1]
            if any(form in text for form in (value, once, json.dumps(once, ensure_ascii=False)[1:-1])):
                leaks.append((name, where))
    return leaks


def refuse_leaks(lines, secrets, out_path):
    """Second guard, after `scrubbed_environment`: a session holding a credential is never written."""
    leaks = find_leaks(lines, secrets)
    if leaks:
        names = sorted({name for name, _ in leaks})
        places = sorted({where for _, where in leaks})
        raise HarnessError(
            f"refusing to write {out_path}: the recording contains the value of {', '.join(names)}, which the "
            f"harness withholds from servers as a credential (in: {', '.join(places[:5])}"
            f"{', ...' if len(places) > 5 else ''}). The server got it some other way (a file, its own "
            "configuration). Remove the source or unset the variable, then record again.")


PREPARE_TIMEOUT = 600


def start_server(entry, sandbox, stderr_path):
    entry = sandbox.expand(entry)
    env = scrubbed_environment()
    env.update({str(k): str(v) for k, v in (entry.get("env") or {}).items()})
    env["REPLAY_FIXTURE"] = sandbox.fixture
    env["TMPDIR"] = sandbox.tmp
    cwd = entry.get("cwd")
    cwd = os.path.join(sandbox.entry_dir, cwd) if cwd else sandbox.fixture
    args = [str(a) for a in entry.get("args", [])]
    open(stderr_path, "wb").close()
    if entry.get("prepare"):
        # Run before every start, from the entry's directory: what makes the server runnable
        # from the tree as it is now (a generated port that copies a package refreshes the copy).
        # Part of starting the server, so no run can skip it.
        with open(stderr_path, "ab") as log:
            try:
                done = subprocess.run(entry["prepare"], cwd=sandbox.entry_dir, env=env, stdin=subprocess.DEVNULL,
                                      stdout=log, stderr=log, timeout=PREPARE_TIMEOUT, check=False)
            except (OSError, subprocess.TimeoutExpired) as exc:
                raise HarnessError(f"\"prepare\" could not run: {type(exc).__name__}: {exc}") from None
        if done.returncode != 0:
            raise HarnessError(f"\"prepare\" failed with exit code {done.returncode}; see {stderr_path}")
    if entry.get("url"):
        return HttpTransport(entry["url"], entry.get("command"), args, env, cwd, stderr_path,
                             ready_timeout=float(entry.get("readyTimeoutSec", 30)),
                             headers=entry.get("headers"))
    return StdioTransport(entry["command"], args, env, cwd, stderr_path)


# ----------------------------------------------------------------------------- JSON-RPC client

class Client:
    def __init__(self, transport, sandbox, timeout, settle=0.03):
        self.transport, self.sandbox, self.timeout, self.settle = transport, sandbox, timeout, settle
        self._next_id = 0
        self.dead = None

    def _event(self, msg):
        """Record a server notification or request; answer requests with fixed, valid replies."""
        event = {"type": "request" if "id" in msg else "notification", "method": msg.get("method")}
        if "params" in msg:
            event["params"] = msg["params"]
        if "id" in msg:
            self.transport.send({"jsonrpc": "2.0", "id": msg["id"], **self._answer(msg)})
        return event

    def _answer(self, msg):
        method, params = msg.get("method"), msg.get("params") or {}
        if method == "ping":
            return {"result": {}}
        if method == "roots/list":
            return {"result": {"roots": [{"uri": "file://" + self.sandbox.fixture, "name": "fixture"}]}}
        if method == "sampling/createMessage":
            return {"result": {"role": "assistant", "model": "replay-model", "stopReason": "endTurn",
                               "content": {"type": "text", "text": "replay sampled text"}}}
        if method == "elicitation/create":
            schema = params.get("requestedSchema") if isinstance(params, dict) else None
            content = synth.synth(schema, everything=True) if isinstance(schema, dict) else {}
            return {"result": {"action": "accept", "content": self.sandbox.expand(content)}}
        return {"error": {"code": -32601, "message": f"replay harness does not implement {method}"}}

    def notify(self, method, params=None):
        msg = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            msg["params"] = params
        self.transport.send(msg)

    def request(self, method, params=None):
        """Send one request. Returns (outcome, events, ms); the outcome is {"result": ..}, {"error": ..},
        {"timeout": seconds} when nothing came back in time, or {"failure": text} when the server is gone."""
        if self.dead:
            return {"failure": self.dead}, [], 0
        self._next_id += 1
        request_id = self._next_id
        msg = {"jsonrpc": "2.0", "id": request_id, "method": method}
        if params is not None:
            msg["params"] = params
        events, started = [], time.monotonic()
        deadline = started + self.timeout
        try:
            self.transport.send(msg)
            while True:
                try:
                    incoming = self.transport.recv(deadline - time.monotonic())
                except Timeout:
                    # Not a failure of the run: recorded as this request's outcome, and expected again
                    # on replay. A late answer is dropped by the id check below.
                    return {"timeout": self.timeout}, events, self._ms(started)
                if not isinstance(incoming, dict):
                    continue
                if "method" in incoming:
                    events.append(self._event(incoming))
                elif incoming.get("id") == request_id:
                    outcome = {"error": incoming["error"]} if "error" in incoming else {"result": incoming.get("result")}
                    elapsed = self._ms(started)
                    # Notifications written just after the response still belong to this call.
                    while True:
                        try:
                            late = self.transport.recv(self.settle)
                        except Timeout:
                            break
                        if isinstance(late, dict) and "method" in late:
                            events.append(self._event(late))
                    return outcome, events, elapsed
        except ServerExited as exc:
            self.dead = str(exc)
            return {"failure": self.dead}, events, self._ms(started)

    @staticmethod
    def _ms(started):
        return round((time.monotonic() - started) * 1000, 1)


# ----------------------------------------------------------------------------- record

def load_cases(path):
    """cases.json: {tool: [{args, note}] | {"cases": [...], "auto": false}, "$resources": {...}, ...}."""
    if not path:
        return {}
    with open(path, encoding="utf-8") as fh:
        raw = json.load(fh)
    if not isinstance(raw, dict):
        raise HarnessError(f"{path}: cases.json must be an object keyed by tool name")
    cases = {}
    for name, value in raw.items():
        if name in ("$comment", "comment"):
            continue
        if name in ("$resources", "$prompts"):
            if not isinstance(value, dict):
                raise HarnessError(f"{path}: {name} must be an object")
            cases[name] = value
            continue
        if name == "$sequence":
            if not isinstance(value, list) or any(
                    not isinstance(c, dict) or not isinstance(c.get("tool"), str)
                    or not isinstance(c.get("_meta", {}), dict) for c in value):
                raise HarnessError(f"{path}: $sequence must be a list of {{tool, args, note}}")
            cases[name] = value
            continue
        spec = {"cases": value, "auto": True} if isinstance(value, list) else value
        if isinstance(spec, dict) and "exclude" in spec:
            reason = spec["exclude"]
            if set(spec) != {"exclude"} or not isinstance(reason, str) or len(reason.strip()) < 10:
                raise HarnessError(f"{path}: {name!r}: \"exclude\" stands alone and is the written reason "
                                   "(at least a short sentence) why the tool is never called")
            cases[name] = {"cases": [], "auto": False, "exclude": reason.strip()}
            continue
        if not isinstance(spec, dict) or not isinstance(spec.get("cases"), list) or set(spec) - {"cases", "auto"}:
            raise HarnessError(f"{path}: {name!r} must be a list of cases or {{\"cases\": [...], \"auto\": bool}}")
        for case in spec["cases"]:
            if not isinstance(case, dict) or "args" not in case or set(case) - {"args", "note", "_meta"} \
                    or not isinstance(case.get("_meta", {}), dict):
                raise HarnessError(f"{path}: every case of {name!r} is {{\"args\": {{...}}, \"note\": \"...\"}}, "
                                   "with an optional \"_meta\" object")
        if spec.get("auto", True) is False and not spec["cases"]:
            raise HarnessError(f"{path}: {name!r} turns auto cases off without giving any; no tool may be skipped")
        cases[name] = {"cases": spec["cases"], "auto": spec.get("auto", True) is not False}
    excluded = [c["tool"] for c in cases.get("$sequence", []) if cases.get(c["tool"], {}).get("exclude")]
    if excluded:
        raise HarnessError(f"{path}: $sequence calls excluded tools: {sorted(set(excluded))}")
    return cases


def excluded_tools(cases):
    """[{"tool", "reason"}] for the tools cases.json keeps out of every automatic call."""
    return [{"tool": name, "reason": spec["exclude"]} for name, spec in sorted(cases.items())
            if not name.startswith("$") and spec.get("exclude")]


class Recorder:
    def __init__(self, client, sandbox):
        self.client, self.sandbox = client, sandbox
        self.lines = []
        self.seq = 0
        self.failures = []
        self.timeouts = []
        self.counts = {}
        self._silent = 0

    def write(self, obj):
        self.lines.append(obj)

    def call(self, label, kind, method, params=None, note=None):
        """Send one request (params may hold ${FIXTURE} tokens) and append the exchange."""
        self.seq += 1
        outcome, events, elapsed = self.client.request(method, self.sandbox.expand(params))
        line = {"type": "exchange", "seq": self.seq, "label": label, "kind": kind,
                "request": {"method": method}, "response": self.sandbox.scrub(outcome),
                "events": self.sandbox.scrub(events), "elapsedMs": elapsed}
        if params is not None:
            line["request"]["params"] = params
        if note:
            line["note"] = note
        self.write(line)
        self.counts[kind] = self.counts.get(kind, 0) + 1
        if "failure" in outcome:
            self.failures.append(f"{label}: {outcome['failure']}")
        if "timeout" in outcome:
            self.timeouts.append(label)
            self._silent += 1
            if self._silent >= MAX_SILENT_REQUESTS:
                raise HarnessError(
                    f"the server has not answered {self._silent} requests in a row (last: {label}); it looks "
                    "hung rather than slow on one call. Exclude the tool that blocks it in cases.json, or fix "
                    "the entry")
        else:
            self._silent = 0
        return outcome

    def notify(self, method, params=None):
        self.seq += 1
        line = {"type": "notify", "seq": self.seq, "request": {"method": method}}
        if params is not None:
            line["request"]["params"] = params
        self.client.notify(method, self.sandbox.expand(params))
        self.write(line)


def _call_params(name, args, seq, meta=None):
    # A progress token on every call, so servers that report progress do so on both sides.
    # A case's own `_meta` is sent with it (and may name another token).
    return {"name": name, "arguments": args, "_meta": {"progressToken": f"replay-{seq}", **(meta or {})}}


def _canon(value):
    return json.dumps(value, sort_keys=True, ensure_ascii=False)


def tree_digest(path):
    """sha256 over a file, or over the relative names and contents of a directory; None if absent."""
    if not path or not os.path.exists(path):
        return None
    digest = hashlib.sha256()
    if os.path.isfile(path):
        with open(path, "rb") as fh:
            digest.update(fh.read())
        return digest.hexdigest()
    for base, dirs, names in os.walk(path):
        dirs.sort()
        for name in sorted(names):
            full = os.path.join(base, name)
            digest.update(os.path.relpath(full, path).encode() + b"\0")
            if os.path.isfile(full):
                with open(full, "rb") as fh:
                    digest.update(fh.read())
            digest.update(b"\0")
    return digest.hexdigest()


def _record_once(entry, entry_path, cases, fixture, timeout, stderr_path, log):
    sandbox = Sandbox(fixture, entry_path)
    transport = None
    try:
        transport = start_server(entry, sandbox, stderr_path)
        rec = Recorder(Client(transport, sandbox, timeout), sandbox)
        _record_all(rec, cases, log)
        return rec
    finally:
        if transport is not None:
            transport.close()
        sandbox.close()


_SCRIPT_SUFFIXES = (".py", ".js", ".mjs", ".cjs", ".ts")


def server_dirs(entry, entry_dir, sandbox=None):
    """Where a server's own code is installed, from its entry: the directory `source` names (the
    directory holding it, when `source` is a file), else the directory of the first script among
    `command` and `args`. Returned as written and with symbolic links resolved; [] when unknown.
    A directory inside the run's fixture or temp directory is left to `fixture-path`."""
    def absolute(path):
        path = path.replace("${ENTRY_DIR}", entry_dir)
        return os.path.normpath(os.path.join(entry_dir, path))

    found = None
    source = entry.get("source")
    if isinstance(source, str) and "${" not in source.replace("${ENTRY_DIR}", ""):
        path = absolute(source)
        found = path if os.path.isdir(path) else os.path.dirname(path) if os.path.isfile(path) else None
    else:
        for arg in [entry.get("command"), *(entry.get("args") or [])]:
            if isinstance(arg, str) and arg.endswith(_SCRIPT_SUFFIXES) and "${FIXTURE}" not in arg \
                    and "${TMPDIR}" not in arg and os.path.isfile(absolute(arg)):
                found = os.path.dirname(absolute(arg))
                break
    if not found or found == os.path.sep:
        return []
    return sorted({found, os.path.realpath(found)})


def session_context(lines):
    """Facts about the ORIGINAL that some rules depend on, read from its recorded answers."""
    capabilities, has_ui, unknown = None, False, None
    for line in lines:
        if line.get("type") != "exchange":
            continue
        method, result = line["request"]["method"], line["response"].get("result")
        if method == "initialize" and isinstance(result, dict):
            capabilities = result.get("capabilities") if isinstance(result.get("capabilities"), dict) else {}
        elif method in ("resources/list", "resources/templates/list") and isinstance(result, dict):
            for item in (result.get("resources") or []) + (result.get("resourceTemplates") or []):
                uri = item.get("uri") or item.get("uriTemplate") if isinstance(item, dict) else None
                has_ui = has_ui or (isinstance(uri, str) and uri.startswith("ui://"))
        elif line.get("kind") == "unknown-tool":
            unknown = line
    return {"originalCapabilities": capabilities, "originalHasUiResources": has_ui, "unknownToolLine": unknown}


def _line_ctx(line, shared, path_tokens):
    request = line["request"]
    params = request.get("params") if isinstance(request.get("params"), dict) else {}
    return {"method": request["method"], "kind": line.get("kind", "valid"), "label": line["label"],
            "tool": params.get("name") if request["method"] == "tools/call" else None,
            "pathTokens": path_tokens, "unstable": line.get("unstable"),
            "originalCapabilities": shared.get("originalCapabilities"),
            "originalHasUiResources": shared.get("originalHasUiResources"),
            "unknownTool": shared.get("unknownTool"), "serverDirs": shared.get("serverDirs")}


MASK_FORM = "server-dir"


def mark_unstable(first, second, dirs=None):
    """Compare two runs of the ORIGINAL; mark what differs on the lines of the first. Returns the count.

    `dirs` is where the original's own code is installed (`server_dirs`). With it the two answers
    are compared with that directory written as ${SERVER_DIR}, as replay will compare them, so the
    text a mark keeps around a changing value is in the form replay tests it in (header
    `"maskForm": "server-dir"`)."""
    one = [l for l in first if l["type"] == "exchange"]
    two = [l for l in second if l["type"] == "exchange"]
    if [l["label"] for l in one] != [l["label"] for l in two]:
        raise HarnessError("the original is not repeatable: the second run produced a different request "
                           "sequence (its listings changed between runs); record with --once and say why")
    shared = session_context(first)
    count = 0
    for line, again in zip(one, two):
        if any(key in side["response"] for key in ("failure", "timeout") for side in (line, again)):
            continue
        # Judged without the marks of an earlier run, so each run adds its own evidence.
        verdict = compare({**line["response"], "events": line.get("events", [])},
                          {**again["response"], "events": again.get("events", [])},
                          {**_line_ctx(line, shared, []), "unstable": None,
                           "serverDirs": {"recorded": dirs or [], "port": dirs or []}}, tokens=True)
        if verdict["verdict"] == "fail":
            found = unstable_entries([d for d in verdict["diffs"] if "tokens" in d])
            line["unstable"] = merge_unstable(line.get("unstable"), found)
            count += 1
    return count


def merge_unstable(known, found):
    """Unstable places of run 1 against one more run, added to those already known.

    Every entry describes run 1's answer, so two string entries for one place share that string:
    the prefix and suffix all runs agree on are the shorter of each.
    """
    def kind(entry):
        return next((k for k in ("order", "absent", "jsonKeyOrder", "prefix", "type") if k in entry), None)

    merged = [dict(e) for e in known or []]
    for entry in found:
        same = next((e for e in merged if e["tokens"] == entry["tokens"] and kind(e) == kind(entry)), None)
        if same is None:
            merged.append(dict(entry))
        elif kind(entry) == "prefix":
            same["prefix"] = min(same["prefix"], entry["prefix"], key=len)
            same["suffix"] = min(same["suffix"], entry["suffix"], key=len)
        elif kind(entry) == "type":
            same["type"] = sorted(set(same["type"]) | set(entry["type"]))
    return merged


def upgrade_marks(lines, dirs):
    """Rewrite the `unstable` marks of a session recorded before `maskForm` into that form.

    Such marks hold the answer of run 1 as it was received, the original's install directory
    included, while replay tests them after `server-install-path` has written that directory as
    ${SERVER_DIR} on both sides: the text kept around a changing value could then match neither
    side. Each mark is cut again out of the recorded answer it describes, rewritten as a whole, so
    a directory is replaced in the mark exactly where it is replaced in the answer."""
    if not dirs:
        return

    def form(text):
        return rewrite_dirs(text, dirs)[0]

    def token(value):
        if isinstance(value, str):
            return value if value == "$json" else form(value)
        return [form(part) if isinstance(part, str) else part for part in value] if isinstance(value, list) else value

    for line in lines:
        answer = None
        for entry in line.get("unstable") or []:
            if "prefix" in entry:
                if answer is None:
                    answer = copy.deepcopy({**line["response"], "events": line.get("events", [])})
                values = []
                visit_path(answer, entry["tokens"], lambda node, key: values.append(node[key]))
                value, prefix, suffix = (values or [None])[0], entry["prefix"], entry["suffix"]
                if isinstance(value, str) and len(value) >= len(prefix) + len(suffix) \
                        and value.startswith(prefix) and value.endswith(suffix):
                    text, (head, tail) = rewrite_dirs(value, dirs, [len(prefix), len(value) - len(suffix)])
                    entry["prefix"], entry["suffix"] = text[:head], text[max(tail, head):]
                else:
                    entry["prefix"], entry["suffix"] = form(prefix), form(suffix)
            entry["tokens"] = [token(t) for t in entry["tokens"]]
            entry["path"] = form(entry["path"])


def timeout_mismatches(first, second, run):
    """Requests that timed out in one run of the original and were answered in another."""
    one = [l for l in first if l["type"] == "exchange"]
    two = [l for l in second if l["type"] == "exchange"]
    return [f"{a['label']}: timed out in one run and answered in another (run 1 against run {run})"
            for a, b in zip(one, two) if ("timeout" in a["response"]) != ("timeout" in b["response"])]


def record(entry_path, out_path, fixture=None, cases_path=None, timeout=30.0, log=print, twice=True, runs=None):
    """Record the original. With `twice` (the default) it is run a second time in a fresh fixture,
    and whatever differs between the two runs is marked `unstable` on the request it belongs to.
    `runs` (default 2, or 1 without `twice`) asks for more runs; each is compared with the first."""
    runs = (2 if twice else 1) if runs is None else int(runs)
    if runs < 1:
        raise HarnessError("--runs must be at least 1")
    entry = load_entry(entry_path)
    cases = load_cases(cases_path)
    secrets = withheld_values(entry)
    timeout = float(entry.get("timeoutSec", timeout))
    stderr_path = out_path + ".stderr.log"
    rec = _record_once(entry, entry_path, cases, fixture, timeout, stderr_path, log)
    # Where the original's own code is: its answers may print that path.
    dirs = server_dirs(entry, os.path.dirname(os.path.abspath(entry_path)))
    done = 1
    for run in range(2, runs + 1):
        if rec.failures:
            break
        again = _record_once(entry, entry_path, cases, fixture, timeout, f"{out_path}.run{run}.stderr.log",
                             lambda text: None)
        refuse_leaks(again.lines, secrets, out_path)
        mark_unstable(rec.lines, again.lines, dirs)
        rec.failures += timeout_mismatches(rec.lines, again.lines, run)
        done = run
    unstable = sum(1 for line in rec.lines if line.get("unstable"))
    excluded = excluded_tools(cases)
    header = {"type": "header", "formatVersion": FORMAT_VERSION, "entry": entry,
              "transport": "http" if entry.get("url") else "stdio",
              "fixture": bool(fixture), "cases": bool(cases_path), "recordedTwice": done >= 2,
              "casesSha256": tree_digest(cases_path), "fixtureSha256": tree_digest(fixture),
              "recordedAt": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds")}
    header["keyOrder"] = "as-sent"
    header["serverDirs"] = dirs
    header["maskForm"] = MASK_FORM  # the unstable marks are written with ${SERVER_DIR}
    if done != 2:
        header["runs"] = done
    if excluded:
        header["excludedTools"] = excluded
    footer = {"type": "footer", "exchanges": sum(rec.counts.values()), "byKind": rec.counts,
              "failures": rec.failures, "unstableRequests": unstable}
    if rec.timeouts:
        footer["timeouts"] = rec.timeouts
    refuse_leaks([header, *rec.lines, footer], secrets, out_path)
    with open(out_path, "w", encoding="utf-8") as out:
        for line in [header, *rec.lines, footer]:
            # The fields of a line are sorted; everything inside keeps its order. Replay sends the
            # recorded params as they stand, so a server that echoes or depends on the order of its
            # arguments is asked exactly what it was asked when recorded.
            out.write(json.dumps({key: line[key] for key in sorted(line)}, ensure_ascii=False) + "\n")
    return {"exchanges": footer["exchanges"], "byKind": rec.counts, "failures": rec.failures,
            "unstable": unstable, "recordedTwice": header["recordedTwice"], "runs": done,
            "timeouts": rec.timeouts, "excluded": excluded, "stderr": stderr_path}


def _record_all(rec, cases, log):
    init = None
    for version in PROTOCOL_VERSIONS:
        init = rec.call(f"initialize:{version}", "protocol", "initialize", {
            "protocolVersion": version, "capabilities": CLIENT_CAPABILITIES, "clientInfo": CLIENT_INFO})
        if "result" in init:
            break
        if "failure" in init or "timeout" in init:
            raise HarnessError("initialize failed: "
                               + init.get("failure", f"no response within {init.get('timeout')}s"))
    if not init or "result" not in init or not isinstance(init["result"], dict):
        raise HarnessError(f"server refused every protocol version: {init}")
    negotiated = init["result"].get("protocolVersion")
    if hasattr(rec.client.transport, "protocol_version"):
        rec.client.transport.protocol_version = negotiated
    rec.notify("notifications/initialized")
    capabilities = init["result"].get("capabilities") or {}
    if "logging" in capabilities:
        rec.call("logging/setLevel", "protocol", "logging/setLevel", {"level": "debug"})
    rec.call("ping:first", "protocol", "ping")

    listed = {}
    for method, field in LIST_METHODS.items():
        items, cursor, page = [], None, 1
        while page <= MAX_PAGES:
            label = method if page == 1 else f"{method}:page{page}"
            outcome = rec.call(label, "list", method, {"cursor": cursor} if cursor else None)
            result = outcome.get("result")
            if not isinstance(result, dict):
                break
            items += [i for i in result.get(field) or [] if isinstance(i, dict)]
            cursor = result.get("nextCursor")
            if not isinstance(cursor, str) or not cursor:
                break
            page += 1
        listed[field] = items

    tools = {t["name"]: t for t in listed["tools"] if isinstance(t.get("name"), str)}
    unknown = [n for n in cases if not n.startswith("$") and n not in tools]
    unknown += [c["tool"] for c in cases.get("$sequence", []) if c["tool"] not in tools]
    if unknown:
        raise HarnessError(f"cases.json names tools the server does not list: {sorted(set(unknown))}")

    for i, case in enumerate(cases.get("$sequence", [])):
        rec.call(f"tools/call:{case['tool']}:sequence:{i}", "valid", "tools/call",
                 _call_params(case["tool"], case.get("args", {}), rec.seq + 1, case.get("_meta")), case.get("note"))

    for name, tool in tools.items():
        schema = tool.get("inputSchema") if isinstance(tool.get("inputSchema"), dict) else {}
        spec = cases.get(name, {"cases": [], "auto": True})
        if spec.get("exclude"):
            log(f"  tool {name}: EXCLUDED, never called ({spec['exclude']})")
            continue
        valid = [dict(c, note=c.get("note") or "cases.json") for c in spec["cases"]]
        if spec["auto"]:
            seen = {_canon(c["args"]) for c in valid}
            valid += [c for c in synth.valid_cases(schema) if _canon(c["args"]) not in seen]
        for i, case in enumerate(valid):
            rec.call(f"tools/call:{name}:valid:{i}", "valid", "tools/call",
                     _call_params(name, case["args"], rec.seq + 1, case.get("_meta")), case["note"])
        for i, (kind, args, note) in enumerate(synth.invalid_cases(schema, valid[0]["args"])):
            rec.call(f"tools/call:{name}:{kind}:{i}", kind, "tools/call",
                     _call_params(name, args, rec.seq + 1), note)
        log(f"  tool {name}: {len(valid)} valid, invalid calls recorded")
    rec.call("tools/call:unknown-tool", "unknown-tool", "tools/call",
             _call_params("__replay_no_such_tool__", {}, rec.seq + 1))

    for resource in listed["resources"]:
        if isinstance(resource.get("uri"), str):
            rec.call(f"resources/read:{rec.sandbox.scrub(resource['uri'])}", "valid", "resources/read",
                     {"uri": rec.sandbox.scrub(resource["uri"])})
    for template in listed["resourceTemplates"]:
        pattern = template.get("uriTemplate")
        if not isinstance(pattern, str):
            continue
        uris = cases.get("$resources", {}).get(pattern) or [synth.expand_template(pattern)]
        for uri in uris:
            rec.call(f"resources/read:{uri}", "valid", "resources/read", {"uri": uri}, f"template {pattern}")
    rec.call("resources/read:unknown-resource", "unknown-resource", "resources/read",
             {"uri": "replay://no-such-resource"})
    resources_cap = capabilities.get("resources")
    if isinstance(resources_cap, dict) and resources_cap.get("subscribe") is True:
        for resource in listed["resources"]:
            if isinstance(resource.get("uri"), str):
                uri = rec.sandbox.scrub(resource["uri"])
                rec.call(f"resources/subscribe:{uri}", "valid", "resources/subscribe", {"uri": uri})
                rec.call(f"resources/unsubscribe:{uri}", "valid", "resources/unsubscribe", {"uri": uri})
    if "completions" in capabilities:
        for template in listed["resourceTemplates"]:
            pattern = template.get("uriTemplate")
            for variable in synth.template_variables(pattern) if isinstance(pattern, str) else []:
                rec.call(f"completion/complete:resource:{pattern}:{variable}", "valid", "completion/complete",
                         {"ref": {"type": "ref/resource", "uri": pattern}, "argument": {"name": variable, "value": ""}})
        for prompt in listed["prompts"]:
            for argument in prompt.get("arguments") or []:
                if isinstance(prompt.get("name"), str) and isinstance(argument, dict) \
                        and isinstance(argument.get("name"), str):
                    rec.call(f"completion/complete:prompt:{prompt['name']}:{argument['name']}", "valid",
                             "completion/complete", {"ref": {"type": "ref/prompt", "name": prompt["name"]},
                                                     "argument": {"name": argument["name"], "value": ""}})

    for prompt in listed["prompts"]:
        name = prompt.get("name")
        if not isinstance(name, str):
            continue
        declared = [a for a in prompt.get("arguments") or [] if isinstance(a, dict) and isinstance(a.get("name"), str)]
        required = [a["name"] for a in declared if a.get("required")]
        variants = [dict(c) for c in cases.get("$prompts", {}).get(name, [])]
        seen = {_canon(v.get("args", {})) for v in variants}
        for note, names in (("auto: required arguments only", required),
                            ("auto: every argument", [a["name"] for a in declared])):
            args = {n: "replay" for n in names}
            if _canon(args) not in seen:
                seen.add(_canon(args))
                variants.append({"args": args, "note": note})
        for i, variant in enumerate(variants):
            rec.call(f"prompts/get:{name}:valid:{i}", "valid", "prompts/get",
                     {"name": name, "arguments": variant.get("args", {})}, variant.get("note"))
        if required:
            args = {n: "replay" for n in required[1:]}
            rec.call(f"prompts/get:{name}:prompt-missing-arg", "prompt-missing-arg", "prompts/get",
                     {"name": name, "arguments": args}, f"required argument {required[0]!r} left out")
    rec.call("prompts/get:unknown-prompt", "unknown-prompt", "prompts/get",
             {"name": "__replay_no_such_prompt__", "arguments": {}})
    rec.call("ping:last", "protocol", "ping")


# ----------------------------------------------------------------------------- replay

def load_session(path):
    header, lines = None, []
    with open(path, encoding="utf-8") as fh:
        for number, raw in enumerate(fh, 1):
            if not raw.strip():
                continue
            try:
                line = json.loads(raw)
            except ValueError as exc:
                raise HarnessError(f"{path}:{number}: not JSON: {exc}") from None
            if line.get("type") == "header":
                header = line
            elif line.get("type") in ("exchange", "notify"):
                lines.append(line)
    if header is None or header.get("formatVersion") != FORMAT_VERSION:
        raise HarnessError(f"{path}: missing header or unsupported formatVersion")
    if not any(l["type"] == "exchange" for l in lines):
        raise HarnessError(f"{path}: session holds no exchanges")
    return header, lines


def check_skip_rules(rules, lines, shared):
    """A request may be skipped only if the original itself answers it differently from run to run."""
    exchanges = [l for l in lines if l["type"] == "exchange"]
    for i, entry in enumerate(rules.get("skip", [])):
        hits = [l for l in exchanges if in_scope(entry, _line_ctx(l, shared, []))]
        if not hits:
            raise RulesError(f"rules.json skip[{i}] matches no request in the session")
        stable = [l["label"] for l in hits if not l.get("unstable")]
        if stable:
            raise RulesError(f"rules.json skip[{i}] covers requests the original answers identically on two runs "
                             f"({', '.join(stable[:5])}{', ...' if len(stable) > 5 else ''}); only a request "
                             "marked unstable in the session may be skipped")


def recorded_server_dirs(header, entry_dir):
    """Where the ORIGINAL's own code was when the session was recorded.

    The session header says (`serverDirs`). A session recorded before that was kept is answered
    from `original.json` next to the port's entry, which names the original's `source`; without
    that file, from the entry kept in the header (which often has no `source`, only a command),
    read as if it stood in the same directory."""
    recorded = header.get("serverDirs")
    if isinstance(recorded, list):
        return recorded
    try:
        with open(os.path.join(entry_dir, "original.json"), encoding="utf-8") as fh:
            original = json.load(fh)
    except (OSError, ValueError):
        original = None
    if not isinstance(original, dict):
        original = header.get("entry") if isinstance(header.get("entry"), dict) else {}
    return server_dirs(original, entry_dir)


def replay(entry_path, session_path, out_path, fixture=None, rules_path=None, timeout=30.0):
    entry = load_entry(entry_path)
    header, lines = load_session(session_path)
    raw_rules = None
    if rules_path:
        with open(rules_path, encoding="utf-8") as fh:
            raw_rules = json.load(fh)
    rules = load_rules(raw_rules)
    shared = session_context(lines)
    check_skip_rules(rules, lines, shared)
    timeout = float(entry.get("timeoutSec", timeout))
    sandbox = Sandbox(fixture, entry_path)
    recorded_dirs = recorded_server_dirs(header, sandbox.entry_dir)
    if header.get("maskForm") != MASK_FORM:
        upgrade_marks(lines, recorded_dirs)
    shared["serverDirs"] = {"recorded": recorded_dirs, "port": server_dirs(entry, sandbox.entry_dir)}
    stderr_path = out_path + ".stderr.log"
    answers = []
    transport = None
    loaded = None
    try:
        transport = start_server(entry, sandbox, stderr_path)
        client = Client(transport, sandbox, timeout)
        cursors = {}
        for line in lines:
            method = line["request"]["method"]
            params = copy.deepcopy(line["request"].get("params"))
            if line["type"] == "notify":
                try:
                    client.notify(method, sandbox.expand(params))
                except ServerExited as exc:
                    client.dead = str(exc)
                continue
            if method in LIST_METHODS and isinstance(params, dict) and "cursor" in params:
                # Cursors are opaque: continue with the cursor the port handed out, not the recorded one.
                params["cursor"] = cursors.get(method, params["cursor"])
            outcome, events, elapsed = client.request(method, sandbox.expand(params))
            if method == "initialize" and isinstance(outcome.get("result"), dict) \
                    and hasattr(transport, "protocol_version"):
                transport.protocol_version = outcome["result"].get("protocolVersion")
            if method in LIST_METHODS and isinstance(outcome.get("result"), dict):
                cursors[method] = outcome["result"].get("nextCursor")
            answers.append((line, outcome, events, elapsed))
        # Before the server is stopped: which build of the binding it has loaded.
        proc = getattr(transport, "proc", None)
        loaded = binding.loaded(proc.pid) if proc is not None and proc.poll() is None else \
            {"loaded": [], "note": "the server was not running at the end of the session"}
    finally:
        if transport is not None:
            transport.close()
        sandbox.close()

    # Judged after the run: telling "bad arguments" from "no such tool" needs the port's answer
    # to the unknown-tool call, which comes late in the session.
    unknown = shared.pop("unknownToolLine")
    if unknown is not None:
        name = unknown["request"]["params"]["name"]
        port_answer = next((o for l, o, _, _ in answers if l is unknown), {})
        shared["unknownTool"] = {
            "recorded": _unknown_tool_shape(unknown["response"], name),
            "port": _unknown_tool_shape(sandbox.scrub(port_answer), name),
        }
    requests = [_judge(line, outcome, events, elapsed, sandbox, rules, shared)
                for line, outcome, events, elapsed in answers]

    result = {
        "formatVersion": FORMAT_VERSION,
        "summary": {**summarise(requests), "excludedTools": len(header.get("excludedTools", []))},
        "session": os.path.abspath(session_path),
        "recordedTwice": bool(header.get("recordedTwice")),
        "excludedTools": header.get("excludedTools", []),
        "server": entry,
        "original": header.get("entry"),
        "rules": raw_rules or {},
        "stderr": stderr_path,
        "binding": loaded,
        "requests": requests,
    }
    with open(out_path, "w", encoding="utf-8") as fh:
        json.dump(result, fh, indent=1, ensure_ascii=False)
        fh.write("\n")
    return result


def _judge(line, outcome, events, elapsed, sandbox, rules, shared):
    ctx = _line_ctx(line, shared, sandbox.path_tokens)
    verdict = {"seq": line["seq"], "label": line["label"], "method": ctx["method"], "kind": ctx["kind"],
               "elapsedMs": {"recorded": line.get("elapsedMs"), "port": elapsed}}
    if line.get("unstable"):
        verdict["unstableInOriginal"] = [e["path"] for e in line["unstable"]]
    recorded = line["response"]
    reason = skip_reason(rules, ctx)
    if reason:
        verdict.update(verdict="skipped", reason=reason, normalisers=[], diffs=[])
    elif "failure" in recorded:
        verdict.update(verdict="fail", normalisers=[], diffs=[{
            "path": "$", "recorded": recorded["failure"], "port": MISSING_NOTE,
            "note": "the ORIGINAL gave no response when recorded; fix the recording"}])
    elif "timeout" in recorded:
        # The original never answered this request, so the port must not either. Events are not
        # compared: how many arrive before the deadline is a matter of timing.
        if "timeout" in outcome:
            verdict.update(verdict="pass", exact=False, timeout=True, normalisers=[], diffs=[])
        else:
            verdict.update(verdict="fail", normalisers=[], diffs=[{
                "path": "$", "recorded": f"no response within {recorded['timeout']}s",
                "port": outcome.get("failure") or {k: outcome[k] for k in ("result", "error") if k in outcome},
                "note": "the original timed out on this request; the port did not"}])
    elif "failure" in outcome or "timeout" in outcome:
        gone = outcome.get("failure") or f"no response within {outcome['timeout']}s"
        verdict.update(verdict="fail", normalisers=[], diffs=[{
            "path": "$", "recorded": "a response", "port": gone, "note": "port gave no response"}])
    else:
        verdict.update(compare({**recorded, "events": line.get("events", [])},
                               {**outcome, "events": events}, ctx, rules))
    return verdict


MISSING_NOTE = "not compared"


def summarise(requests):
    """Three states: `pass`, `pass-with-waivers` (a hand-written rule was needed), `fail`."""
    counts = {"pass": 0, "fail": 0, "skipped": 0}
    fired, waivers = {}, {}
    exact = 0

    def waive(rule, reason, label):
        entry = waivers.setdefault((rule, reason), {"rule": rule, "reason": reason, "requests": []})
        entry["requests"].append(label)

    for req in requests:
        counts[req["verdict"]] += 1
        exact += 1 if req.get("exact") else 0
        if req["verdict"] == "skipped":
            waive("skip", req["reason"], req["label"])
        for entry in req.get("normalisers", []):
            fired[entry["name"]] = fired.get(entry["name"], 0) + 1
            if entry.get("waiver"):
                waive(entry["name"], entry.get("reason", ""), req["label"])
    passed = counts["fail"] == 0 and counts["pass"] > 0
    verdict = "fail" if not passed else "pass-with-waivers" if waivers else "pass"
    return {"verdict": verdict, "pass": passed, "requests": len(requests),
            "passed": counts["pass"], "failed": counts["fail"], "skipped": counts["skipped"],
            "timeouts": sum(1 for req in requests if req.get("timeout")),
            "exact": exact, "normalisers": dict(sorted(fired.items())), "waivers": list(waivers.values())}
