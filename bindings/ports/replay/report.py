#!/usr/bin/env python3
"""Walk every port directory and write bindings/ports/STATUS.json and STATUS.md.

    python bindings/ports/replay/report.py            # read each port's result.json
    python bindings/ports/replay/report.py --verify   # re-run every replay first (port.json + session.jsonl)

A port lives at bindings/ports/<ecosystem>/<id>/ (see README.md for the files it must hold).
"""

import argparse
import datetime
import json
import os
import re
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
PORTS = os.path.dirname(HERE)
NOT_ECOSYSTEMS = {"replay", "upstream", "manifest"}
REQUIRED = ["original.json", "port.json", "cases.json", "rules.json", "session.jsonl", "result.json", "PORT.md"]
LINES_CHANGED = re.compile(r"^Lines changed:\s*\+(\d+)\s+-(\d+)", re.MULTILINE)


def _load(path):
    try:
        with open(path, encoding="utf-8") as fh:
            return json.load(fh)
    except (OSError, ValueError):
        return None


def _verify(port_dir):
    """Re-run the replay from the files in the port directory; returns the fresh result or an error string."""
    sys.path[:] = [p for p in sys.path if os.path.abspath(p or os.getcwd()) != HERE]
    if PORTS not in sys.path:
        sys.path.insert(0, PORTS)
    from replay.compare import RulesError
    from replay.session import HarnessError, replay

    fixture = os.path.join(port_dir, "fixture")
    rules = os.path.join(port_dir, "rules.json")
    with tempfile.TemporaryDirectory(prefix="replay-verify-") as tmp:
        try:
            return replay(os.path.join(port_dir, "port.json"), os.path.join(port_dir, "session.jsonl"),
                          os.path.join(tmp, "result.json"), fixture if os.path.isdir(fixture) else None,
                          rules if os.path.exists(rules) else None)
        except (HarnessError, RulesError, OSError, ValueError) as exc:
            return f"{type(exc).__name__}: {exc}"


def session_coverage(path):
    """Tools the session lists, and which of them lack the calls `record` always makes."""
    tools, valid, invalid = [], {}, {}
    try:
        with open(path, encoding="utf-8") as fh:
            lines = [json.loads(line) for line in fh if line.strip()]
    except (OSError, ValueError):
        return None, ["session.jsonl is not readable JSONL"]
    for line in lines:
        if line.get("type") != "exchange":
            continue
        request, response = line.get("request", {}), line.get("response", {})
        if request.get("method") == "tools/list" and isinstance(response.get("result"), dict):
            tools += [t.get("name") for t in response["result"].get("tools") or [] if isinstance(t, dict)]
        elif request.get("method") == "tools/call":
            name = (request.get("params") or {}).get("name")
            bucket = valid if line.get("kind") == "valid" else invalid
            bucket[name] = bucket.get(name, 0) + 1
    problems = [f"session has no valid call of tool {t!r}" for t in tools if not valid.get(t)]
    problems += [f"session has fewer than two invalid calls of tool {t!r}" for t in tools if invalid.get(t, 0) < 2]
    if not any(l.get("type") == "exchange" and l.get("kind") == "unknown-tool" for l in lines):
        problems.append("session has no unknown-tool call")
    return len(tools), problems


def inspect(ecosystem, port_id, port_dir, verify=False):
    row = {"ecosystem": ecosystem, "id": port_id, "verdict": "missing", "requests": 0, "passed": 0,
           "failed": 0, "skipped": 0, "exact": 0, "tools": None, "normalisers": {}, "rules": {},
           "linesChanged": None,
           "problems": []}
    for name in REQUIRED:
        if not os.path.exists(os.path.join(port_dir, name)):
            row["problems"].append(f"{name} missing")

    if os.path.exists(os.path.join(port_dir, "session.jsonl")):
        row["tools"], problems = session_coverage(os.path.join(port_dir, "session.jsonl"))
        row["problems"] += problems
    original, port = _load(os.path.join(port_dir, "original.json")), _load(os.path.join(port_dir, "port.json"))
    if original is not None and original == port:
        row["problems"].append("port.json is identical to original.json: the port would be the original")

    result = _load(os.path.join(port_dir, "result.json"))
    if verify and os.path.exists(os.path.join(port_dir, "port.json")) \
            and os.path.exists(os.path.join(port_dir, "session.jsonl")):
        fresh = _verify(port_dir)
        if isinstance(fresh, str):
            row["problems"].append(f"verify could not run: {fresh}")
            result = None
        else:
            if result and result.get("summary", {}).get("verdict") != fresh["summary"]["verdict"]:
                row["problems"].append("result.json disagrees with a fresh replay; fresh verdict used")
            result = fresh
        row["verified"] = True
    if isinstance(result, dict) and isinstance(result.get("summary"), dict):
        summary = result["summary"]
        row.update({k: summary.get(k, 0) for k in ("requests", "passed", "failed", "skipped", "exact")})
        row["normalisers"] = summary.get("normalisers", {})
        row["verdict"] = "pass" if summary.get("pass") is True and summary.get("failed") == 0 else "fail"
        session = os.path.join(port_dir, "session.jsonl")
        if not verify and os.path.exists(session) and \
                os.path.getmtime(session) > os.path.getmtime(os.path.join(port_dir, "result.json")):
            row["problems"].append("result.json is older than session.jsonl; replay again")

    rules = _load(os.path.join(port_dir, "rules.json"))
    if isinstance(rules, dict):
        row["rules"] = {k: len(v) for k, v in rules.items() if isinstance(v, list) and v}

    try:
        with open(os.path.join(port_dir, "PORT.md"), encoding="utf-8") as fh:
            match = LINES_CHANGED.search(fh.read())
        if match:
            row["linesChanged"] = {"added": int(match.group(1)), "removed": int(match.group(2))}
        else:
            row["problems"].append("PORT.md has no 'Lines changed: +A -R' line (paste the output of `replay.py loc`)")
    except OSError:
        pass
    return row


def collect(root, verify=False):
    rows = []
    for ecosystem in sorted(os.listdir(root)):
        eco_dir = os.path.join(root, ecosystem)
        if ecosystem in NOT_ECOSYSTEMS or ecosystem.startswith(".") or not os.path.isdir(eco_dir):
            continue
        for port_id in sorted(os.listdir(eco_dir)):
            port_dir = os.path.join(eco_dir, port_id)
            if os.path.isdir(port_dir) and not port_id.startswith("."):
                rows.append(inspect(ecosystem, port_id, port_dir, verify))
    return rows


def build_status(rows, verified):
    totals = {"ports": len(rows), "pass": 0, "fail": 0, "missing": 0, "complete": 0, "byEcosystem": {}}
    for row in rows:
        totals[row["verdict"]] += 1
        totals["complete"] += 1 if row["verdict"] == "pass" and not row["problems"] else 0
        eco = totals["byEcosystem"].setdefault(row["ecosystem"], {"ports": 0, "pass": 0, "fail": 0, "missing": 0})
        eco["ports"] += 1
        eco[row["verdict"]] += 1
    return {"generatedAt": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
            "verified": verified, "totals": totals, "ports": rows}


def render_markdown(status):
    totals = status["totals"]
    lines = [
        "# Port replay status",
        "",
        f"Generated {status['generatedAt']} by `bindings/ports/replay/report.py`"
        + (" with `--verify` (every replay re-run)." if status["verified"] else " from each port's `result.json`."),
        "",
        f"**{totals['pass']} of {totals['ports']} ports pass their recorded replay** "
        f"({totals['fail']} fail, {totals['missing']} have no result; {totals['complete']} pass with every required file present).",
        "",
    ]
    for eco, t in totals["byEcosystem"].items():
        lines.append(f"- {eco}: {t['pass']}/{t['ports']} pass")
    lines += [
        "",
        "| Ecosystem | Server | Replay | Tools | Requests | Matched | Byte-for-byte | Skipped | Normalisers fired | Per-server rules | Lines changed | Problems |",
        "|---|---|---|---|---|---|---|---|---|---|---|---|",
    ]
    for row in status["ports"]:
        fired = ", ".join(f"{k} x{v}" for k, v in row["normalisers"].items()) or "none"
        rules = ", ".join(f"{k} {v}" for k, v in row["rules"].items()) or "none"
        loc = f"+{row['linesChanged']['added']} -{row['linesChanged']['removed']}" if row["linesChanged"] else "?"
        lines.append(f"| {row['ecosystem']} | {row['id']} | {row['verdict'].upper()} | "
                     f"{'?' if row['tools'] is None else row['tools']} | {row['requests']} | "
                     f"{row['passed']} | {row['exact']} | {row['skipped']} | {fired} | {rules} | {loc} | "
                     f"{'; '.join(row['problems']) or ''} |")
    return "\n".join(lines) + "\n"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--root", default=PORTS, help="directory holding <ecosystem>/<id>/ (default: bindings/ports)")
    parser.add_argument("--out", help="directory to write STATUS.json and STATUS.md to (default: --root)")
    parser.add_argument("--verify", action="store_true", help="re-run every replay instead of trusting result.json")
    args = parser.parse_args(argv)
    status = build_status(collect(args.root, args.verify), args.verify)
    out = args.out or args.root
    with open(os.path.join(out, "STATUS.json"), "w", encoding="utf-8") as fh:
        json.dump(status, fh, indent=1)
        fh.write("\n")
    with open(os.path.join(out, "STATUS.md"), "w", encoding="utf-8") as fh:
        fh.write(render_markdown(status))
    t = status["totals"]
    print(f"{t['pass']}/{t['ports']} ports pass ({t['fail']} fail, {t['missing']} without a result); "
          f"wrote {os.path.join(out, 'STATUS.json')} and STATUS.md")
    return 0


if __name__ == "__main__":
    sys.exit(main())
