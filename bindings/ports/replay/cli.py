"""Command line: record, replay, selftest, loc."""

import argparse
import json
import sys

from .compare import RulesError
from .loc import format_loc, loc
from .session import HarnessError, record, replay


def _short(value, limit=300):
    text = json.dumps(value, ensure_ascii=False, sort_keys=True)
    return text if len(text) <= limit else text[:limit] + f"... ({len(text)} chars)"


def print_result(result, out=sys.stdout, max_diffs=6):
    summary = result["summary"]
    dead = [r for r in result["requests"] if r["verdict"] == "fail" and r["diffs"]
            and r["diffs"][0].get("note") == "port gave no response"]
    for req in result["requests"]:
        if req in dead[1:]:
            continue  # one line for a server that died, not one per remaining request
        if req["verdict"] == "fail":
            print(f"FAIL  #{req['seq']} {req['label']}", file=out)
            for d in req["diffs"][:max_diffs]:
                note = f"  ({d['note']})" if d.get("note") else ""
                print(f"        {d['path']}{note}\n          recorded: {_short(d['recorded'])}\n"
                      f"          port:     {_short(d['port'])}", file=out)
            if len(req["diffs"]) > max_diffs:
                print(f"        ... {len(req['diffs']) - max_diffs} more differences in the result file", file=out)
        elif req["verdict"] == "skipped":
            print(f"SKIP  #{req['seq']} {req['label']}: {req['reason']}", file=out)
    if len(dead) > 1:
        print(f"      ... {len(dead) - 1} more requests got no response from the port; see {result['stderr']}", file=out)
    fired = ", ".join(f"{k} x{v}" for k, v in summary["normalisers"].items()) or "none"
    print(f"{summary['verdict'].upper()}: {summary['passed']}/{summary['requests']} requests match "
          f"({summary['exact']} byte-for-byte), {summary['failed']} differ, {summary['skipped']} skipped; "
          f"normalisers fired: {fired}", file=out)


def main(argv=None):
    parser = argparse.ArgumentParser(prog="replay", description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    p = sub.add_parser("record", help="run the original server and record a session")
    p.add_argument("--server-json", required=True)
    p.add_argument("--out", required=True)
    p.add_argument("--fixture")
    p.add_argument("--cases")
    p.add_argument("--timeout", type=float, default=30.0, help="seconds to wait for each response")

    p = sub.add_parser("replay", help="run a port against a recorded session and compare")
    p.add_argument("--server-json", required=True)
    p.add_argument("--session", required=True)
    p.add_argument("--out", required=True)
    p.add_argument("--fixture")
    p.add_argument("--rules")
    p.add_argument("--timeout", type=float, default=30.0)
    p.add_argument("--quiet", action="store_true")

    p = sub.add_parser("selftest", help="prove the harness on the bundled sample servers")
    p.add_argument("--keep", help="directory to keep sessions and results in")
    p.add_argument("--http-port", type=int, default=8401)

    p = sub.add_parser("loc", help="lines changed between an original and its port")
    p.add_argument("--original", required=True)
    p.add_argument("--port", required=True)
    p.add_argument("--json", action="store_true")

    args = parser.parse_args(argv)
    try:
        if args.command == "record":
            info = record(args.server_json, args.out, args.fixture, args.cases, args.timeout,
                          log=lambda text: print(text, file=sys.stderr))
            kinds = ", ".join(f"{k} {v}" for k, v in sorted(info["byKind"].items()))
            print(f"recorded {info['exchanges']} exchanges to {args.out} ({kinds}); stderr in {info['stderr']}")
            for failure in info["failures"]:
                print(f"NO RESPONSE  {failure}")
            return 1 if info["failures"] else 0
        if args.command == "replay":
            result = replay(args.server_json, args.session, args.out, args.fixture, args.rules, args.timeout)
            if not args.quiet:
                print_result(result)
            return 0 if result["summary"]["pass"] else 1
        if args.command == "selftest":
            from .selftest import selftest
            return selftest(args.keep, args.http_port)
        if args.command == "loc":
            report = loc(args.original, args.port)
            print(json.dumps(report, indent=1) if args.json else format_loc(report))
            return 0
    except (HarnessError, RulesError, FileNotFoundError) as exc:
        print(f"replay: {exc}", file=sys.stderr)
        return 2
    return 2
