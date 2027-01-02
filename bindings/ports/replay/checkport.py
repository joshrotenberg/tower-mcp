"""`check-port <dir>`: everything a porting agent runs for one port, in one command."""

import json
import os
import re

from .loc import format_loc, loc
from .session import HarnessError, load_session, record, replay, tree_digest

_LINES = re.compile(r"^Lines changed:.*$", re.MULTILINE)


def _json(path):
    with open(path, encoding="utf-8") as fh:
        return json.load(fh)


def needs_recording(port_dir):
    """Why session.jsonl must be (re)recorded, or None if it still matches original.json, cases and fixture."""
    session = os.path.join(port_dir, "session.jsonl")
    if not os.path.exists(session):
        return "no session.jsonl yet"
    try:
        header, _ = load_session(session)
    except HarnessError as exc:
        return f"session.jsonl is unusable ({exc})"
    if header.get("entry") != _json(os.path.join(port_dir, "original.json")):
        return "original.json changed since the recording"
    if not header.get("recordedTwice"):
        return "the session was recorded once, not twice"
    cases, fixture = os.path.join(port_dir, "cases.json"), os.path.join(port_dir, "fixture")
    if header.get("casesSha256") != tree_digest(cases if os.path.exists(cases) else None):
        return "cases.json changed since the recording"
    if header.get("fixtureSha256") != tree_digest(fixture if os.path.isdir(fixture) else None):
        return "fixture/ changed since the recording"
    return None


def port_loc(port_dir):
    """Lines changed, from the "source" paths in original.json and port.json; None if either is missing."""
    sources = []
    for name in ("original.json", "port.json"):
        source = _json(os.path.join(port_dir, name)).get("source")
        if not isinstance(source, str):
            return None
        sources.append(os.path.normpath(os.path.join(port_dir, source)))
    return loc(*sources)


def check_port(port_dir, rerecord=False, timeout=30.0, log=print):
    port_dir = os.path.abspath(port_dir)
    for name in ("original.json", "port.json"):
        if not os.path.exists(os.path.join(port_dir, name)):
            raise HarnessError(f"{port_dir}: {name} is missing")

    def optional(name, want_dir=False):
        path = os.path.join(port_dir, name)
        return path if (os.path.isdir(path) if want_dir else os.path.isfile(path)) else None

    session = os.path.join(port_dir, "session.jsonl")
    fixture, cases, rules = optional("fixture", True), optional("cases.json"), optional("rules.json")
    why = "--rerecord" if rerecord else needs_recording(port_dir)
    if why:
        log(f"recording the original twice ({why})")
        info = record(os.path.join(port_dir, "original.json"), session, fixture, cases, timeout,
                      log=lambda text: None)
        if info["failures"]:
            raise HarnessError("the original left requests unanswered: " + "; ".join(info["failures"][:5]))
        log(f"  {info['exchanges']} requests recorded, {info['unstable']} differ between the two runs"
            + (f", {len(info['timeouts'])} timed out (recorded as timeouts)" if info["timeouts"] else "")
            + (f", {len(info['excluded'])} tool(s) excluded" if info["excluded"] else ""))
    else:
        log("session.jsonl is current; not recording again")

    result_path = os.path.join(port_dir, "result.json")
    result = replay(os.path.join(port_dir, "port.json"), session, result_path, fixture, rules, timeout)
    report = port_loc(port_dir)
    if report is not None:
        result["loc"] = report
        with open(result_path, "w", encoding="utf-8") as fh:
            json.dump(result, fh, indent=1, ensure_ascii=False)
            fh.write("\n")
        line = format_loc(report).splitlines()[0]
        port_md = os.path.join(port_dir, "PORT.md")
        if os.path.exists(port_md):
            with open(port_md, encoding="utf-8") as fh:
                text = fh.read()
            if _LINES.search(text):
                with open(port_md, "w", encoding="utf-8") as fh:
                    fh.write(_LINES.sub(lambda _: line, text, count=1))
        log(line)
    else:
        log('lines changed: not computed (add "source" to original.json and port.json)')
    return result
