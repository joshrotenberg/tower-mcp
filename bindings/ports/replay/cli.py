"""Command line: record, replay, check-port, selftest, loc."""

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
    for tool in result.get("excludedTools", []):
        print(f"EXCLUDED  tool {tool['tool']} is never called: {tool['reason']}", file=out)
    for module in (result.get("binding") or {}).get("loaded") or []:
        print(f"BINDING  {module.get('kind')} native {str(module.get('nativeSha256'))[:12]} "
              f"package {str(module.get('packageSha256'))[:12]}  {module.get('path')}"
              + (f"  ({module['error']})" if module.get("error") else ""), file=out)
    for waiver in summary.get("waivers", []):
        print(f"WAIVER  {waiver['rule']} on {len(waiver['requests'])} request(s): {waiver['reason']}", file=out)
    fired = ", ".join(f"{k} x{v}" for k, v in summary["normalisers"].items()) or "none"
    print(f"{summary['verdict'].upper()}: {summary['passed']}/{summary['requests']} requests match "
          f"({summary['exact']} byte-for-byte), {summary['failed']} differ, {summary['skipped']} skipped; "
          f"normalisers fired: {fired}"
          + (f"; {summary['timeouts']} timed out on both sides" if summary.get("timeouts") else "")
          + (f"; {summary['excludedTools']} tool(s) excluded" if summary.get("excludedTools") else ""), file=out)


def main(argv=None):
    parser = argparse.ArgumentParser(prog="replay", description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    p = sub.add_parser("record", help="run the original server and record a session")
    p.add_argument("--server-json", required=True)
    p.add_argument("--out", required=True)
    p.add_argument("--fixture")
    p.add_argument("--cases")
    p.add_argument("--timeout", type=float, default=30.0, help="seconds to wait for each response")
    group = p.add_mutually_exclusive_group()
    group.add_argument("--twice", action="store_true", default=True,
                       help="record two runs and mark what differs between them as unstable (default)")
    group.add_argument("--once", action="store_true", help="record a single run; nothing can be marked unstable")
    group.add_argument("--runs", type=int, metavar="N",
                       help="record N runs (default 2); each further run is compared with the first, to catch "
                            "instability that two runs miss")

    p = sub.add_parser("replay", help="run a port against a recorded session and compare")
    p.add_argument("--server-json", required=True)
    p.add_argument("--session", required=True)
    p.add_argument("--out", required=True)
    p.add_argument("--fixture")
    p.add_argument("--rules")
    p.add_argument("--timeout", type=float, default=30.0)
    p.add_argument("--quiet", action="store_true")

    p = sub.add_parser("check-port", help="record if needed, replay, count lines: one command per port")
    p.add_argument("port_dir")
    p.add_argument("--rerecord", action="store_true", help="record the original again even if nothing changed")
    p.add_argument("--timeout", type=float, default=30.0)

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
                          log=lambda text: print(text, file=sys.stderr), twice=not args.once, runs=args.runs)
            kinds = ", ".join(f"{k} {v}" for k, v in sorted(info["byKind"].items()))
            count = "two" if info["runs"] == 2 else str(info["runs"])
            runs = f"{count} runs, {info['unstable']} requests differ between them" if info["recordedTwice"] \
                else "ONE run: unstable answers are not marked"
            if info["timeouts"]:
                runs += f"; {len(info['timeouts'])} request(s) timed out and are recorded as timeouts"
            if info["excluded"]:
                runs += f"; {len(info['excluded'])} tool(s) excluded"
            print(f"recorded {info['exchanges']} exchanges to {args.out} ({kinds}); {runs}; stderr in {info['stderr']}")
            for label in info["timeouts"]:
                print(f"TIMEOUT  {label}")
            for tool in info["excluded"]:
                print(f"EXCLUDED  tool {tool['tool']}: {tool['reason']}")
            for failure in info["failures"]:
                print(f"NO RESPONSE  {failure}")
            return 1 if info["failures"] else 0
        if args.command == "replay":
            result = replay(args.server_json, args.session, args.out, args.fixture, args.rules, args.timeout)
            if not args.quiet:
                print_result(result)
            return 0 if result["summary"]["pass"] else 1
        if args.command == "check-port":
            from .checkport import check_port
            result = check_port(args.port_dir, args.rerecord, args.timeout)
            print_result(result)
            return 0 if result["summary"]["pass"] else 1
        if args.command == "selftest":
            from .selftest import selftest
            return selftest(args.keep, args.http_port)
        if args.command == "loc":
            report = loc(args.original, args.port)
            print(json.dumps(report, indent=1) if args.json else format_loc(report))
            return 0
    except (HarnessError, RulesError, FileNotFoundError, json.JSONDecodeError) as exc:
        print(f"replay: {exc}", file=sys.stderr)
        return 2
    return 2
