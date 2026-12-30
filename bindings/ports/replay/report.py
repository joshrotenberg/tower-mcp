#!/usr/bin/env python3
"""Walk every port directory and write bindings/ports/STATUS.json and STATUS.md.

    python bindings/ports/replay/report.py                  # re-runs every replay (port.json + session.jsonl)
    python bindings/ports/replay/report.py --trust-results  # quick look: read each port's result.json instead

Three states per port: `pass` (no hand-written rule was needed), `pass-with-waivers`, `fail`.
Only `pass` counts toward the headline number. A pass is not "identical bytes": next to matched /
total the report gives, per port, how many answers were equal before any normaliser ran
("byte-for-byte") and how often each normaliser was needed.

STATUS.md may carry hand-written sections below the line MARKER; they are kept when the file is
written again.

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
# Which binding the ports of an ecosystem run on (see binding.py).
BINDING_KIND = {"npm": "node", "pypi": "python"}
REQUIRED = ["original.json", "port.json", "cases.json", "rules.json", "session.jsonl", "result.json", "PORT.md"]
MARKER = "<!-- report.py writes everything above this line; what follows is kept as it is -->"
LINES_CHANGED = re.compile(r"^Lines changed:\s*\+(\d+)\s+-(\d+)", re.MULTILINE)


def _load(path):
    try:
        with open(path, encoding="utf-8") as fh:
            return json.load(fh)
    except (OSError, ValueError):
        return None


def _package():
    """Make `replay` importable as a package when this file is run as a script."""
    sys.path[:] = [p for p in sys.path if os.path.abspath(p or os.getcwd()) != HERE]
    if PORTS not in sys.path:
        sys.path.insert(0, PORTS)


def _verify(port_dir):
    """Re-run the replay from the files in the port directory; returns the fresh result or an error string."""
    _package()
    from replay.checkport import port_loc
    from replay.compare import RulesError
    from replay.session import HarnessError, replay

    fixture = os.path.join(port_dir, "fixture")
    rules = os.path.join(port_dir, "rules.json")
    with tempfile.TemporaryDirectory(prefix="replay-verify-") as tmp:
        try:
            fresh = replay(os.path.join(port_dir, "port.json"), os.path.join(port_dir, "session.jsonl"),
                           os.path.join(tmp, "result.json"), fixture if os.path.isdir(fixture) else None,
                           rules if os.path.exists(rules) else None)
            lines = port_loc(port_dir)
            if lines is not None:
                fresh["loc"] = lines
            return fresh
        except (HarnessError, RulesError, OSError, ValueError) as exc:
            return f"{type(exc).__name__}: {exc}"


def session_coverage(path):
    """Tools the session lists, and which of them lack the calls `record` always makes."""
    tools, valid, invalid, excluded = [], {}, {}, {}
    try:
        with open(path, encoding="utf-8") as fh:
            lines = [json.loads(line) for line in fh if line.strip()]
    except (OSError, ValueError):
        return None, ["session.jsonl is not readable JSONL"]
    for line in lines:
        if line.get("type") == "header":
            excluded = {t.get("tool"): t.get("reason") for t in line.get("excludedTools") or [] if isinstance(t, dict)}
        if line.get("type") != "exchange":
            continue
        request, response = line.get("request", {}), line.get("response", {})
        if request.get("method") == "tools/list" and isinstance(response.get("result"), dict):
            tools += [t.get("name") for t in response["result"].get("tools") or [] if isinstance(t, dict)]
        elif request.get("method") == "tools/call":
            name = (request.get("params") or {}).get("name")
            bucket = valid if line.get("kind") == "valid" else invalid
            bucket[name] = bucket.get(name, 0) + 1
    # An excluded tool is a stated coverage gap: reported once, with its reason, and still a problem.
    problems = [f"tool {t!r} is excluded from the replay and never called ({excluded[t]})"
                for t in tools if t in excluded]
    called = [t for t in tools if t not in excluded]
    problems += [f"session has no valid call of tool {t!r}" for t in called if not valid.get(t)]
    problems += [f"session has fewer than two invalid calls of tool {t!r}" for t in called if invalid.get(t, 0) < 2]
    if not any(l.get("type") == "exchange" and l.get("kind") == "unknown-tool" for l in lines):
        problems.append("session has no unknown-tool call")
    return len(tools), problems


def inspect(ecosystem, port_id, port_dir, verify=False, current=None):
    row = {"ecosystem": ecosystem, "id": port_id, "verdict": "missing", "requests": 0, "passed": 0,
           "failed": 0, "skipped": 0, "exact": 0, "normalised": 0, "tools": None, "normalisers": {}, "waivers": [],
           "rules": {},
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
                # The difference may not come back on the next run: keep what was seen.
                kept = os.path.join(tempfile.gettempdir(), f"replay-failed-{port_id}.json")
                with open(kept, "w", encoding="utf-8") as out:
                    json.dump(fresh, out, indent=2, ensure_ascii=False)
                print(f"{port_id}: fresh replay kept in {kept}", file=sys.stderr)
            result = fresh
        row["verified"] = True
    if isinstance(result, dict) and isinstance(result.get("summary"), dict):
        summary = result["summary"]
        row.update({k: summary.get(k, 0) for k in ("requests", "passed", "failed", "skipped", "exact")})
        row["normalisers"] = summary.get("normalisers", {})
        row["waivers"] = summary.get("waivers", [])
        clean = summary.get("pass") is True and summary.get("failed") == 0
        row["verdict"] = "fail" if not clean else "pass-with-waivers" if row["waivers"] else "pass"
        if not result.get("recordedTwice"):
            row["problems"].append("session was recorded once; record twice so unstable answers are marked")
        if isinstance(result.get("loc"), dict):
            row["linesChanged"] = {"added": result["loc"].get("added"), "removed": result["loc"].get("removed")}
        session = os.path.join(port_dir, "session.jsonl")
        if not verify and os.path.exists(session) and \
                os.path.getmtime(session) > os.path.getmtime(os.path.join(port_dir, "result.json")):
            row["problems"].append("result.json is older than session.jsonl; replay again")

        # Which build of the binding the port loaded. A match on another build than the current
        # one is not a result for this tree, so it does not count as a pass.
        kind = BINDING_KIND.get(ecosystem)
        if kind and current is not None:
            _package()
            from replay.binding import judge
            row["binding"], wrong = judge(result.get("binding"), kind, current)
            identified = "unavailable" not in (result.get("binding") or {"x": 1})
            if wrong:
                row["problems"] += wrong
                if identified:
                    row["bindingMismatch"] = True
                    row["replayVerdict"], row["verdict"] = row["verdict"], "fail"

    rules = _load(os.path.join(port_dir, "rules.json"))
    if isinstance(rules, dict):
        row["rules"] = {k: len(v) for k, v in rules.items() if isinstance(v, list) and v}

    try:
        with open(os.path.join(port_dir, "PORT.md"), encoding="utf-8") as fh:
            match = LINES_CHANGED.search(fh.read())
        if match and row["linesChanged"] is None:
            row["linesChanged"] = {"added": int(match.group(1)), "removed": int(match.group(2))}
        elif not match and row["linesChanged"] is None:
            row["problems"].append("lines changed unknown: add \"source\" to original.json and port.json, "
                                   "or a 'Lines changed: +A -R' line to PORT.md")
    except OSError:
        pass
    return row


def collect(root, verify=False, current=None):
    rows = []
    for ecosystem in sorted(os.listdir(root)):
        eco_dir = os.path.join(root, ecosystem)
        if ecosystem in NOT_ECOSYSTEMS or ecosystem.startswith(".") or not os.path.isdir(eco_dir):
            continue
        for port_id in sorted(os.listdir(eco_dir)):
            port_dir = os.path.join(eco_dir, port_id)
            if os.path.isdir(port_dir) and not port_id.startswith("."):
                rows.append(inspect(ecosystem, port_id, port_dir, verify, current))
    return rows


def _sum(rows):
    """Requests, matches, byte-for-byte matches and normaliser firings over some ports."""
    total = {"ports": len(rows), "requests": 0, "matched": 0, "byteForByte": 0, "normalised": 0, "normalisers": {}}
    for row in rows:
        total["requests"] += row["requests"]
        total["matched"] += row["passed"]
        total["byteForByte"] += row["exact"]
        total["normalised"] += row["normalised"]
        for name, count in row["normalisers"].items():
            total["normalisers"][name] = total["normalisers"].get(name, 0) + count
    total["normalisers"] = dict(sorted(total["normalisers"].items()))
    return total


def binding_status(rows, current):
    """Per binding kind: the current build, the builds the ports ran on, and what is wrong."""
    out = {}
    for ecosystem, kind in BINDING_KIND.items():
        mine = [row for row in rows if row["ecosystem"] == ecosystem]
        if not mine:
            continue
        now = (current or {}).get(kind) or {}
        builds = {}
        for row in mine:
            ran = row.get("binding") or {}
            builds.setdefault(f"{ran.get('nativeSha256')}/{ran.get('packageSha256')}", []).append(row["id"])
        problems = list(now.get("problems") or [])
        if "missing" in now:
            problems.append(now["missing"])
        if len(builds) > 1:
            problems.append(f"the {ecosystem} ports ran on {len(builds)} different builds of the binding")
        stale = [row["id"] for row in mine if row.get("bindingMismatch")]
        if stale:
            problems.append(f"{len(stale)} port(s) did not run on the current build: {', '.join(stale)}")
        out[kind] = {"ecosystem": ecosystem, "current": {k: now.get(k) for k in
                                                       ("nativeSha256", "packageSha256", "wheelSha256", "from")
                                                       if now.get(k)},
                     "ranOn": [{"nativeSha256": key.split("/")[0], "packageSha256": key.split("/")[1], "ports": ids}
                               for key, ids in sorted(builds.items(), key=lambda item: -len(item[1]))],
                     "problems": problems, "ok": not problems}
    return out


def build_status(rows, verified, current=None):
    totals = {"ports": len(rows), "pass": 0, "pass-with-waivers": 0, "fail": 0, "missing": 0, "complete": 0,
              "byEcosystem": {}}
    for row in rows:
        # Matched only after a normaliser rewrote both sides (or, rarely, as a timeout on both).
        row["normalised"] = max(row["passed"] - row["exact"], 0)
        totals[row["verdict"]] += 1
        totals["complete"] += 1 if row["verdict"] == "pass" and not row["problems"] else 0
        eco = totals["byEcosystem"].setdefault(row["ecosystem"], {"ports": 0, "pass": 0, "pass-with-waivers": 0, "fail": 0, "missing": 0})
        eco["ports"] += 1
        eco[row["verdict"]] += 1
    totals["answers"] = _sum(rows)
    for name, eco in totals["byEcosystem"].items():
        eco["answers"] = _sum([row for row in rows if row["ecosystem"] == name])
    return {"generatedAt": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
            "verified": verified, "totals": totals, "binding": binding_status(rows, current), "ports": rows}


def _share(part, whole):
    return f"{part} ({100 * part / whole:.0f}%)" if whole else str(part)


def _fired(normalisers):
    return ", ".join(f"{k} x{v}" for k, v in normalisers.items()) or "none"


def render_markdown(status):
    totals = status["totals"]
    answers = totals["answers"]
    lines = [
        "# Port replay status",
        "",
        f"Generated {status['generatedAt']} by `bindings/ports/replay/report.py`"
        + (" (every replay re-run)." if status["verified"] else " from each port's `result.json` (NOT re-run)."),
        "",
        f"**{totals['pass']} of {totals['ports']} ports pass their recorded replay with no waiver.** "
        f"{totals['pass-with-waivers']} more pass only with hand-written waivers, {totals['fail']} fail, "
        f"{totals['missing']} have no result. {totals['complete']} pass with every required file present.",
        "",
        f"**A pass is not identical bytes.** Of {answers['requests']} requests, {answers['matched']} matched; "
        f"{_share(answers['byteForByte'], answers['requests'])} were answered byte-for-byte as recorded, and "
        f"{answers['normalised']} matched only after a named normaliser rewrote both sides. "
        "\"Byte-for-byte\" means the answer and its notifications are the same JSON values as the recording "
        "before any normaliser runs (object key order and the spelling of a number aside; every string, "
        "the text of every content block included, character for character). The normalisers and what "
        "each one forgives are in `replay/README.md`.",
        "",
        "| Ecosystem | Ports | Pass | With waivers | Fail | Requests | Matched | Byte-for-byte | Matched only normalised |",
        "|---|---|---|---|---|---|---|---|---|",
    ]
    for eco, t in totals["byEcosystem"].items():
        a = t["answers"]
        lines.append(f"| {eco} | {t['ports']} | {t['pass']} | {t['pass-with-waivers']} | {t['fail']} | {a['requests']} | "
                     f"{a['matched']} | {_share(a['byteForByte'], a['requests'])} | {a['normalised']} |")
    lines += [
        "",
        "## Per port",
        "",
        "| Ecosystem | Server | Replay | Matched / total | Byte-for-byte | Normalisers fired (requests) | Per-server rules | Tools | Skipped | Lines changed | Problems |",
        "|---|---|---|---|---|---|---|---|---|---|---|",
    ]
    for row in status["ports"]:
        rules = ", ".join(f"{k} {v}" for k, v in row["rules"].items()) or "none"
        loc = f"+{row['linesChanged']['added']} -{row['linesChanged']['removed']}" if row["linesChanged"] else "?"
        lines.append(f"| {row['ecosystem']} | {row['id']} | {row['verdict'].upper()} | "
                     f"{row['passed']} / {row['requests']} | {_share(row['exact'], row['requests'])} | "
                     f"{_fired(row['normalisers'])} | {rules} | "
                     f"{'?' if row['tools'] is None else row['tools']} | {row['skipped']} | {loc} | "
                     f"{'; '.join(row['problems']) or ''} |")
    lines += [
        "",
        "## Normalisers",
        "",
        "Requests on which each rule changed what differed (a request can need more than one).",
        "",
        "| Normaliser | " + " | ".join(totals["byEcosystem"]) + " | All |",
        "|---|" + "---|" * (len(totals["byEcosystem"]) + 1),
    ]
    for name in answers["normalisers"]:
        per = [str(t["answers"]["normalisers"].get(name, 0)) for t in totals["byEcosystem"].values()]
        lines.append(f"| `{name}` | " + " | ".join(per) + f" | {answers['normalisers'][name]} |")
    if status.get("binding"):
        lines += [
            "",
            "## Binding",
            "",
            "The build each port loaded, read from the running server (`/proc/<pid>/maps`) by the replay, "
            "against what the tree builds now. `native` is the sha256 of the addon / `_native` module; "
            "`package` is a sha256 over the JavaScript / Python files of the package next to it. "
            "A port that ran on another build is reported as FAIL above, whatever its replay said.",
            "",
            "| Binding | Current native | Current package | Ports on it | Other builds | Problems |",
            "|---|---|---|---|---|---|",
        ]
        for kind, info in status["binding"].items():
            now = info["current"]
            on = [b for b in info["ranOn"] if b["nativeSha256"] == now.get("nativeSha256")
                  and b["packageSha256"] == now.get("packageSha256")]
            others = [b for b in info["ranOn"] if b not in on]
            total = sum(len(b["ports"]) for b in info["ranOn"])
            other = "; ".join(f"{str(b['nativeSha256'])[:12]} / {str(b['packageSha256'])[:12]}: {', '.join(b['ports'])}"
                              for b in others) or "none"
            lines.append(f"| {kind} ({info['ecosystem']}) | `{now.get('nativeSha256', '?')}` | "
                         f"`{now.get('packageSha256', '?')}` | {sum(len(b['ports']) for b in on)} of {total} | "
                         f"{other} | {'; '.join(info['problems']) or ''} |")
        wheel = (status["binding"].get("python") or {}).get("current", {}).get("wheelSha256")
        if wheel:
            lines += ["", f"Wheel: `{os.path.basename(status['binding']['python']['current']['from'])}`, sha256 `{wheel}`."]
    waived = [row for row in status["ports"] if row["waivers"]]
    if waived:
        lines += ["", "## Waivers", "", "Each is a hand-written rule the replay needed; the reason is the porter's."]
        for row in waived:
            lines += ["", f"### {row['ecosystem']}/{row['id']}", ""]
            for waiver in row["waivers"]:
                lines.append(f"- `{waiver['rule']}` on {len(waiver['requests'])} request(s) "
                             f"({', '.join(waiver['requests'][:3])}{', ...' if len(waiver['requests']) > 3 else ''}): "
                             f"{waiver['reason']}")
    return "\n".join(lines) + "\n"


def kept_sections(path):
    """The hand-written part of an existing STATUS.md: MARKER and everything after it."""
    try:
        with open(path, encoding="utf-8") as fh:
            text = fh.read()
    except OSError:
        return ""
    at = text.find(MARKER)
    return "\n" + text[at:] if at >= 0 else ""


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--root", default=PORTS, help="directory holding <ecosystem>/<id>/ (default: bindings/ports)")
    parser.add_argument("--out", help="directory to write STATUS.json and STATUS.md to (default: --root)")
    parser.add_argument("--verify", action="store_true", help="re-run every replay (the default)")
    parser.add_argument("--trust-results", action="store_true",
                        help="read each result.json without re-running; the output is marked as not verified")
    parser.add_argument("--bindings", help="the bindings directory whose build the ports must have run on "
                                           "(default: the one holding --root when that is bindings/ports; "
                                           "with another --root nothing is compared unless this is given)")
    args = parser.parse_args(argv)
    verify = not args.trust_results
    _package()
    from replay.binding import current_build
    bindings = args.bindings or (os.path.dirname(PORTS) if os.path.abspath(args.root) == PORTS else None)
    current = current_build(bindings) if bindings else None
    status = build_status(collect(args.root, verify, current), verify, current)
    out = args.out or args.root
    with open(os.path.join(out, "STATUS.json"), "w", encoding="utf-8") as fh:
        json.dump(status, fh, indent=1)
        fh.write("\n")
    kept = kept_sections(os.path.join(out, "STATUS.md"))
    with open(os.path.join(out, "STATUS.md"), "w", encoding="utf-8") as fh:
        fh.write(render_markdown(status) + kept)
    t = status["totals"]
    print(f"{t['pass']}/{t['ports']} ports pass, {t['pass-with-waivers']} pass with waivers "
          f"({t['fail']} fail, {t['missing']} without a result); "
          f"wrote {os.path.join(out, 'STATUS.json')} and STATUS.md")
    wrong = [f"{kind}: {problem}" for kind, info in status["binding"].items() for problem in info["problems"]]
    for problem in wrong:
        print(f"BINDING  {problem}", file=sys.stderr)
    return 1 if wrong else 0


if __name__ == "__main__":
    sys.exit(main())
