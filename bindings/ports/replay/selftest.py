"""Selftest: the harness must pass an original against itself and catch every deliberate alteration."""

import json
import os
import re
import shutil
import sys
import tempfile

from .session import record, replay

HERE = os.path.dirname(os.path.abspath(__file__))
SAMPLES = os.path.join(HERE, "samples")
FIXTURE = os.path.join(SAMPLES, "fixture")

# (variant, text to find, replacement, label that must fail, JSON path that must be reported)
PY_VARIANTS = [
    ("changed tool description", '"""Add two integers."""', '"""Add two whole numbers."""',
     r"^tools/list$", r"\$\.result\.tools\[name=add\]\.description$"),
    ("changed result text", "{greeting}, {name}", "{greeting} {name}",
     r"^tools/call:greet:valid:0$", r"\$\.result\.content\[0\]\.text$"),
    ("error turned into success", 'raise ToolError(f"deliberate failure: {reason}")',
     'return f"deliberate failure: {reason}"',
     r"^tools/call:fail:valid:0$", r"^\$$"),
    ("missing tool", "@mcp.tool\ndef add(", "def add(",
     r"^tools/list$", r"\$\.result\.tools\[name=add\]$"),
]
JS_VARIANTS = [
    ("changed tool description", '"Add two numbers."', '"Add two values."',
     r"^tools/list$", r"\$\.result\.tools\[name=add\]\.description$"),
    ("changed result text", '`${greeting}, ${name}', '`${greeting} ${name}',
     r"^tools/call:greet:valid:0$", r"\$\.result\.content\[0\]\.text$"),
    ("error turned into success", "throw new Error(`deliberate failure: ${reason}`);",
     "return { content: [{ type: \"text\", text: `deliberate failure: ${reason}` }] };",
     r"^tools/call:fail:valid:0$", r"^\$$"),
    ("missing tool", 'server.registerTool(\n  "add",', 'Array.of(\n  "add",',
     r"^tools/list$", r"\$\.result\.tools\[name=add\]$"),
]


class Check:
    def __init__(self):
        self.failed = 0

    def __call__(self, ok, text):
        print(("  ok    " if ok else "  WRONG ") + text)
        self.failed += 0 if ok else 1


def _entry(path, command, args, extra=None):
    with open(path, "w", encoding="utf-8") as fh:
        json.dump({"command": command, "args": args, **(extra or {})}, fh)
    return path


def _first_diff(result, label_re, path_re):
    for req in result["requests"]:
        if req["verdict"] == "fail" and re.search(label_re, req["label"]):
            for d in req["diffs"]:
                if re.search(path_re, d["path"]):
                    return req, d
    return None, None


def _short(value):
    text = json.dumps(value, ensure_ascii=False, sort_keys=True)
    return text if len(text) <= 110 else text[:110] + "..."


def _run_family(name, check, work, original_entry, variants, source, make_variant_entry, cases=None):
    print(f"\n[{name}]")
    session = os.path.join(work, f"{name}.session.jsonl")
    info = record(original_entry, session, FIXTURE, cases, log=lambda text: None)
    check(not info["failures"] and info["exchanges"] > 20,
          f"recorded {info['exchanges']} exchanges from the original, every request answered")
    kinds = info["byKind"]
    check(kinds.get("valid", 0) >= 4 and kinds.get("invalid-missing", 0) >= 4 and kinds.get("invalid-type", 0) >= 4
          and kinds.get("unknown-tool") == 1,
          f"every tool called with valid and invalid arguments ({kinds})")

    result = replay(original_entry, session, os.path.join(work, f"{name}.self.result.json"), FIXTURE)
    summary = result["summary"]
    allowed = set(summary["normalisers"]) <= {"fixture-path"}
    check(summary["pass"] and summary["failed"] == 0 and allowed,
          f"original replayed against itself: {summary['passed']}/{summary['requests']} match, "
          f"normalisers fired: {summary['normalisers'] or 'none'}")

    with open(source, encoding="utf-8") as fh:
        text = fh.read()
    for i, (title, find, replace_with, label_re, path_re) in enumerate(variants):
        if text.count(find) != 1:
            check(False, f"{title}: sample source no longer contains the text to alter ({find!r})")
            continue
        entry = make_variant_entry(i, text.replace(find, replace_with))
        result = replay(entry, session, os.path.join(work, f"{name}.variant{i}.result.json"), FIXTURE)
        req, d = _first_diff(result, label_re, path_re)
        summary = result["summary"]
        # The copy must still be a working server: the harness has to catch the alteration itself.
        alive = result["requests"][0]["verdict"] == "pass" and result["requests"][-1]["verdict"] == "pass"
        check(not summary["pass"] and req is not None and alive,
              f"altered copy ({title}) FAILS: {summary['failed']}/{summary['requests']} requests differ"
              + ("" if alive else " (the altered server did not run)")
              + ("" if req is not None else " (but not at the expected place)"))
        if d:
            note = f" [{d['note']}]" if d.get("note") else ""
            print(f"          {req['label']}  {d['path']}{note}\n"
                  f"            recorded: {_short(d['recorded'])}\n            port:     {_short(d['port'])}")
    return session


def selftest(keep=None, http_port=8401):
    python = os.path.join(HERE, ".venv", "bin", "python")
    node = shutil.which("node")
    node_dir = os.path.join(SAMPLES, "node")
    problems = []
    if not os.path.exists(python):
        problems.append("FastMCP sample needs a venv:  cd bindings/ports/replay && uv venv .venv && "
                        "uv pip install -p .venv/bin/python fastmcp")
    if not node or not os.path.isdir(os.path.join(node_dir, "node_modules", "@modelcontextprotocol", "sdk")):
        problems.append("TypeScript SDK sample needs its packages:  cd bindings/ports/replay/samples/node && npm install")
    if problems:
        print("selftest cannot run:\n  " + "\n  ".join(problems), file=sys.stderr)
        return 2

    work = os.path.abspath(keep) if keep else tempfile.mkdtemp(prefix="replay-selftest-")
    os.makedirs(work, exist_ok=True)
    check = Check()
    created = []
    env = {"env": {"FASTMCP_LOG_LEVEL": "ERROR", "FASTMCP_CHECK_FOR_UPDATES": "off"}}
    try:
        py_source = os.path.join(SAMPLES, "fastmcp_server.py")
        py_entry = _entry(os.path.join(work, "fastmcp.entry.json"), python, [py_source], env)

        def py_variant(i, text):
            path = os.path.join(work, f"fastmcp_variant{i}.py")
            with open(path, "w", encoding="utf-8") as fh:
                fh.write(text)
            return _entry(os.path.join(work, f"fastmcp.variant{i}.entry.json"), python, [path], env)

        py_session = _run_family("fastmcp", check, work, py_entry, PY_VARIANTS, py_source, py_variant,
                                 os.path.join(SAMPLES, "cases.json"))

        http_entry = _entry(os.path.join(work, "fastmcp.http.entry.json"), python,
                            [py_source, "--http", str(http_port)],
                            {**env, "url": f"http://127.0.0.1:{http_port}/mcp"})
        result = replay(http_entry, py_session, os.path.join(work, "fastmcp.http.result.json"), FIXTURE)
        summary = result["summary"]
        check(summary["pass"], f"same server over streamable HTTP (port {http_port}) matches the stdio recording: "
                               f"{summary['passed']}/{summary['requests']}")

        js_source = os.path.join(node_dir, "server.mjs")
        js_entry = _entry(os.path.join(work, "ts-sdk.entry.json"), node, [js_source])

        def js_variant(i, text):
            # Next to the original so that `import` finds the same node_modules.
            path = os.path.join(node_dir, f".selftest-variant{i}.mjs")
            created.append(path)
            with open(path, "w", encoding="utf-8") as fh:
                fh.write(text)
            return _entry(os.path.join(work, f"ts-sdk.variant{i}.entry.json"), node, [path])

        _run_family("ts-sdk", check, work, js_entry, JS_VARIANTS, js_source, js_variant)
    finally:
        for path in created:
            if os.path.exists(path):
                os.remove(path)
        if not keep:
            shutil.rmtree(work, ignore_errors=True)

    print(f"\nselftest: {'PASS' if not check.failed else f'FAIL ({check.failed} wrong)'}"
          + (f"; files kept in {work}" if keep else ""))
    return 1 if check.failed else 0
