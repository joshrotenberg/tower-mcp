"""Selftest: the harness must pass an original against itself, catch every deliberate alteration,
and show each built-in excuse both firing where it should and not hiding a real difference."""

import json
import os
import re
import shutil
import sys
import tempfile

from .compare import RulesError
from .session import record, replay

HERE = os.path.dirname(os.path.abspath(__file__))
SAMPLES = os.path.join(HERE, "samples")
FIXTURE = os.path.join(SAMPLES, "fixture")

# Altered copies that must FAIL: (title, text to find, replacement, [labels that must fail], path reported)
PY_BROKEN = [
    ("changed tool description", '"""Add two integers."""', '"""Add two whole numbers."""',
     ["tools/list"], r"\$\.result\.tools\[name=add\]\.description$"),
    ("changed result text", "{greeting}, {name}", "{greeting} {name}",
     ["tools/call:greet:valid:0"], r"\$\.result\.content\[0\]\.text$"),
    ("error turned into success", 'raise ToolError(f"deliberate failure: {reason}")',
     'return f"deliberate failure: {reason}"', ["tools/call:fail:valid:0"], r"^\$$"),
    ("missing tool: valid AND invalid calls must fail", "@mcp.tool\ndef add(", "def add(",
     ["tools/list", "tools/call:add:valid:0", "tools/call:add:invalid-missing:0", "tools/call:add:invalid-type:1"],
     r"\$\.result\.tools\[name=add\]$"),
    ("unstable-in-original does not hide the stable field next to the token", '"ttl_unit": "s"', '"ttl_unit": "ms"',
     ["tools/call:issue_token:valid:0"], r"\$\.result\.structuredContent\.ttl_unit$"),
    ("unstable-in-original does not hide the text around the timestamp", "} ok\"", "} done\"",
     ["tools/call:stamp:valid:0"], r"\$\.result\.content\[0\]\.text$"),
    ("framework-fingerprint does not hide the server's own _meta", "@mcp.tool\ndef add(",
     '@mcp.tool(meta={"owner": "billing"})\ndef add(', ["tools/list"], r"\$\.result\.tools\[name=add\]\._meta"),
]
JS_BROKEN = [
    ("changed tool description", '"Add two numbers."', '"Add two values."',
     ["tools/list"], r"\$\.result\.tools\[name=add\]\.description$"),
    ("changed result text", '`${greeting}, ${name}', '`${greeting} ${name}',
     ["tools/call:greet:valid:0"], r"\$\.result\.content\[0\]\.text$"),
    ("error turned into success", "throw new Error(`deliberate failure: ${reason}`);",
     "return { content: [{ type: \"text\", text: `deliberate failure: ${reason}` }] };",
     ["tools/call:fail:valid:0"], r"^\$$"),
    ("missing tool: valid AND invalid calls must fail", 'server.registerTool(\n  "add",', 'Array.of(\n  "add",',
     ["tools/list", "tools/call:add:valid:0", "tools/call:add:invalid-missing:0", "tools/call:add:invalid-type:1"],
     r"\$\.result\.tools\[name=add\]$"),
    ("default-isError-false does not hide isError: true", "text: String(a + b) }] })",
     "text: String(a + b) }], isError: true })", ["tools/call:add:valid:0"], r"^\$$"),
    ("changed completion values", '["javascript", "typescript"]', '["javascript", "python"]',
     ["completion/complete:prompt:review:language"], r"\$\.result\.completion\.values\[1\]$"),
]
# Altered copies that must still PASS, with the named normaliser reported: (title, find, replacement, normaliser)
PY_COSMETIC = [
    ("FastMCP tags only change _meta.fastmcp", "@mcp.tool\ndef add(", '@mcp.tool(tags={"math"})\ndef add(',
     "framework-fingerprint"),
]
JS_COSMETIC = [
    ("isError: false spelled out", "text: String(a + b) }] })", "text: String(a + b) }], isError: false })",
     "default-isError-false"),
]


class Check:
    def __init__(self):
        self.failed = 0

    def __call__(self, ok, text):
        print(("  ok    " if ok else "  WRONG ") + text)
        self.failed += 0 if ok else 1


def _write(path, value):
    with open(path, "w", encoding="utf-8") as fh:
        if isinstance(value, str):
            fh.write(value)
        else:
            json.dump(value, fh)
    return path


def _short(value):
    text = json.dumps(value, ensure_ascii=False, sort_keys=True)
    return text if len(text) <= 110 else text[:110] + "..."


def _alive(result):
    """The altered copy must still be a working server: the harness has to catch the alteration itself."""
    return result["requests"][0]["verdict"] == "pass" and result["requests"][-1]["verdict"] == "pass"


def _run_family(name, check, work, original_entry, source, make_entry, broken, cosmetic, cases=None):
    print(f"\n[{name}]")
    session = os.path.join(work, f"{name}.session.jsonl")
    info = record(original_entry, session, FIXTURE, cases, log=lambda text: None)
    kinds = info["byKind"]
    check(not info["failures"] and info["recordedTwice"] and kinds.get("valid", 0) >= 4
          and kinds.get("invalid-missing", 0) >= 4 and kinds.get("invalid-type", 0) >= 4 and kinds.get("unknown-tool") == 1,
          f"original recorded twice: {info['exchanges']} requests, every tool called with valid and invalid "
          f"arguments, {info['unstable']} requests differ between the two runs")

    result = replay(original_entry, session, os.path.join(work, f"{name}.self.result.json"), FIXTURE)
    summary = result["summary"]
    check(summary["verdict"] == "pass" and set(summary["normalisers"]) <= {"fixture-path", "unstable-in-original"},
          f"original replayed against itself: {summary['passed']}/{summary['requests']} match, verdict "
          f"{summary['verdict']}, normalisers fired: {summary['normalisers'] or 'none'}")

    with open(source, encoding="utf-8") as fh:
        text = fh.read()
    for i, (title, find, replace_with, labels, path_re) in enumerate(broken):
        if find not in text:
            check(False, f"{title}: sample source no longer contains the text to alter ({find!r})")
            continue
        entry = make_entry(f"broken{i}", text.replace(find, replace_with, 1))
        result = replay(entry, session, os.path.join(work, f"{name}.broken{i}.result.json"), FIXTURE)
        failed = {r["label"]: r for r in result["requests"] if r["verdict"] == "fail"}
        missed = [label for label in labels if label not in failed]
        shown = next(((failed[labels[0]], d) for d in failed.get(labels[0], {}).get("diffs", [])
                      if re.search(path_re, d["path"])), None)
        ok = result["summary"]["verdict"] == "fail" and not missed and shown is not None and _alive(result)
        check(ok, f"altered copy FAILS ({title}): {len(failed)}/{len(result['requests'])} requests differ"
              + (f"; NOT caught: {missed}" if missed else "")
              + ("" if _alive(result) else "; the altered server did not run")
              + ("" if shown or missed else "; not at the expected path"))
        if shown:
            req, d = shown
            note = f" [{d['note']}]" if d.get("note") else ""
            print(f"          {req['label']}  {d['path']}{note}\n"
                  f"            recorded: {_short(d['recorded'])}\n            port:     {_short(d['port'])}")
            for label in labels[1:]:
                if label in failed:
                    first = failed[label]["diffs"][0]
                    print(f"          {label}  {first['path']}: {_short(first['recorded'])} vs {_short(first['port'])}")
    for i, (title, find, replace_with, normaliser) in enumerate(cosmetic):
        if find not in text:
            check(False, f"{title}: sample source no longer contains the text to alter ({find!r})")
            continue
        entry = make_entry(f"cosmetic{i}", text.replace(find, replace_with, 1))
        result = replay(entry, session, os.path.join(work, f"{name}.cosmetic{i}.result.json"), FIXTURE)
        summary = result["summary"]
        check(summary["verdict"] == "pass" and summary["normalisers"].get(normaliser, 0) >= 1,
              f"cosmetic copy PASSES ({title}): verdict {summary['verdict']}, {normaliser} fired "
              f"x{summary['normalisers'].get(normaliser, 0)}")
    return session


def _waiver_checks(check, work, session, entry, make_entry, text):
    """Hand-written rules: an ignore turns a pass into pass-with-waivers; a skip of a stable request is refused."""
    altered = make_entry("waiver", text.replace('"""Add two integers."""', '"""Add two whole numbers."""', 1))
    rules = _write(os.path.join(work, "waiver.rules.json"), {"ignore": [{
        "path": "$.result.tools[*].description", "methods": ["tools/list"],
        "reason": "selftest: descriptions deliberately waived"}]})
    result = replay(altered, session, os.path.join(work, "waiver.result.json"), FIXTURE, rules)
    waivers = result["summary"]["waivers"]
    check(result["summary"]["verdict"] == "pass-with-waivers" and len(waivers) == 1,
          f"an ignore rule that was needed gives verdict {result['summary']['verdict']}, "
          f"waivers listed: {[w['rule'] for w in waivers]}")
    result = replay(entry, session, os.path.join(work, "idle.result.json"), FIXTURE, rules)
    check(result["summary"]["verdict"] == "pass" and not result["summary"]["waivers"],
          f"the same rule on a port that does not need it: verdict {result['summary']['verdict']}, no waiver")

    for label, expect_ok in (("^tools/call:add:valid:0$", False), ("^tools/call:issue_token:valid:0$", True)):
        rules = _write(os.path.join(work, "skip.rules.json"), {"skip": [{
            "labels": label, "reason": "selftest: trying to skip this request"}]})
        try:
            result = replay(entry, session, os.path.join(work, "skip.result.json"), FIXTURE, rules)
            accepted, verdict = True, result["summary"]["verdict"]
        except RulesError as exc:
            accepted, verdict = False, f"refused ({str(exc)[:70]}...)"
        check(accepted == expect_ok and (not expect_ok or verdict == "pass-with-waivers"),
              f"skip of {'an unstable' if expect_ok else 'a stable'} request {label}: {verdict}")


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
    env = {"FASTMCP_LOG_LEVEL": "ERROR", "FASTMCP_CHECK_FOR_UPDATES": "off"}
    try:
        py_source = os.path.join(SAMPLES, "fastmcp_server.py")
        py_entry = _write(os.path.join(work, "fastmcp.entry.json"), {"command": python, "args": [py_source], "env": env})

        def py_variant(tag, text):
            path = _write(os.path.join(work, f"fastmcp_{tag}.py"), text)
            return _write(os.path.join(work, f"fastmcp.{tag}.entry.json"), {"command": python, "args": [path], "env": env})

        py_session = _run_family("fastmcp", check, work, py_entry, py_source, py_variant, PY_BROKEN, PY_COSMETIC,
                                 os.path.join(SAMPLES, "cases.json"))
        with open(py_source, encoding="utf-8") as fh:
            _waiver_checks(check, work, py_session, py_entry, py_variant, fh.read())

        http_entry = _write(os.path.join(work, "fastmcp.http.entry.json"), {
            "command": python, "args": [py_source, "--http", str(http_port)], "env": env,
            "url": f"http://127.0.0.1:{http_port}/mcp"})
        summary = replay(http_entry, py_session, os.path.join(work, "fastmcp.http.result.json"), FIXTURE)["summary"]
        check(summary["verdict"] == "pass",
              f"same server over streamable HTTP (port {http_port}) matches the stdio recording: "
              f"{summary['passed']}/{summary['requests']}")

        js_source = os.path.join(node_dir, "server.mjs")
        js_entry = _write(os.path.join(work, "ts-sdk.entry.json"), {"command": node, "args": [js_source]})

        def js_variant(tag, text):
            # Next to the original so that `import` finds the same node_modules.
            path = os.path.join(node_dir, f".selftest-{tag}.mjs")
            created.append(path)
            _write(path, text)
            return _write(os.path.join(work, f"ts-sdk.{tag}.entry.json"), {"command": node, "args": [path]})

        _run_family("ts-sdk", check, work, js_entry, js_source, js_variant, JS_BROKEN, JS_COSMETIC)
    finally:
        for path in created:
            if os.path.exists(path):
                os.remove(path)
        if not keep:
            shutil.rmtree(work, ignore_errors=True)

    print(f"\nselftest: {'PASS' if not check.failed else f'FAIL ({check.failed} wrong)'}"
          + (f"; files kept in {work}" if keep else ""))
    return 1 if check.failed else 0
