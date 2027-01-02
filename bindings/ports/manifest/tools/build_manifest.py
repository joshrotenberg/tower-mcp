#!/usr/bin/env python3
"""Probe every staged upstream server and write ../servers.json, ../spares.json and ../probe/*.jsonl.

Prerequisites (see ../README.md): servers installed under bindings/ports/upstream/, fixtures generated with
make_fixtures.sh, pg_fixture.sh start, jupyter_fixture.sh start. Run with the system python:
    python3 -I build_manifest.py [--facts-only] [id ...]        (no ids = all 50)
Third-party servers are started with HOME pointed at a per-server scratch dir so they cannot write into the
real home directory.
"""
import concurrent.futures as cf
import glob
import json
import os
import re
import shutil
import subprocess
import sys
import urllib.parse

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from catalog import SERVERS, UPS  # noqa: E402


def on_github(url):
    """True when the URL's host is github.com (not merely a URL that mentions it)."""
    host = urllib.parse.urlsplit(url).hostname or ""
    return host == "github.com" or host == "www.github.com"

MAN = os.path.dirname(HERE)
PROBE = MAN + "/probe"
DL = json.load(open(HERE + "/downloads.json"))
NPM_REPOS = json.load(open(HERE + "/npm_repos.json"))
DATE = DL["fetched"]


def sh(a, **kw):
    return subprocess.run(a, capture_output=True, text=True, **kw)


def full_env(s):
    w = f"{UPS}/_work/{s['id']}"
    h = w + "/home"
    return {"HOME": h, "XDG_CONFIG_HOME": h + "/.config", "XDG_DATA_HOME": h + "/.local/share",
            "XDG_CACHE_HOME": h + "/.cache", **s["env"]}


def run_probe(s):
    up = f"{UPS}/{s['ecosystem']}/{s['dir']}"
    w = f"{UPS}/_work/{s['id']}"
    if s["id"] != "py-jupyter-mcp-server":  # its work dir holds the running Jupyter fixture
        shutil.rmtree(w, ignore_errors=True)
    os.makedirs(w + "/home", exist_ok=True)
    os.makedirs(w + "/root", exist_ok=True)
    os.makedirs(s["cwd"], exist_ok=True)
    env = {**os.environ, **full_env(s)}
    cmd = [up + "/" + s["command"], *s["args"]]
    out = f"{PROBE}/{s['id']}.jsonl"
    p = sh(["python3", "-I", HERE + "/probe.py", out, s["cwd"], str(s["tmo"]), "--", *cmd], env=env)
    summary = json.loads(p.stdout) if p.stdout.strip().startswith("{") else {"init": False, "err": p.stderr[-300:]}
    c = sh(["python3", "-I", HERE + "/call.py", f"{PROBE}/{s['id']}.call.jsonl", s["cwd"], str(s["tmo"]),
            json.dumps(s["smoke"]), "--", *cmd], env=env)
    calls = json.loads(c.stdout) if c.stdout.strip().startswith("{") else {"init": False, "results": []}
    for f in (out + ".stderr", f"{PROBE}/{s['id']}.call.jsonl.stderr"):  # keep stderr out of the repo
        if os.path.exists(f):
            shutil.move(f, w + "/" + os.path.basename(f))
    return summary, calls


def first_line(path):
    try:
        for line in open(path, errors="replace"):
            if line.strip():
                return line.strip()[:80]
    except OSError:
        pass
    return None


def licence_kind(path):
    """Name the licence from the text of the licence file itself (first match wins)."""
    t = open(path, errors="replace").read(6000)
    for name, pat in (("Apache-2.0 for new code, MIT for not-yet-relicensed contributions (MCP project notice)",
                       r"licensing transition from the MIT License to the Apache License"),
                      ("MIT", r"MIT License|Permission is hereby granted, free of charge"),
                      ("Apache-2.0", r"Apache License\s+Version 2\.0"), ("AGPL-3.0", r"GNU AFFERO GENERAL PUBLIC"),
                      ("GPL-3.0", r"GNU GENERAL PUBLIC LICENSE\s+Version 3"), ("BSD", r"Redistribution and use"),
                      ("ISC", r"ISC License|Permission to use, copy, modify, and/or distribute")):
        if re.search(pat, t):
            return name
    return "unrecognised: " + (first_line(path) or "")


def py_facts(s):
    up = f"{UPS}/pypi/{s['dir']}"
    sp = glob.glob(up + "/.venv/lib/python*/site-packages")[0]
    norm = re.sub(r"[-_.]+", "_", s["package"]).lower()
    di = [x for x in glob.glob(sp + "/*.dist-info")
          if re.sub(r"[-_.]+", "_", os.path.basename(x)).lower().startswith(norm + "-")
          or re.sub(r"[-_.]+", "_", os.path.basename(x)).lower().rsplit("_", 1)[0].startswith(norm + "_")]
    di = [x for x in di if re.match(re.escape(norm) + r"[-_]\d", re.sub(r"[-_.]+", "_", os.path.basename(x)).lower())][0]
    meta = open(di + "/METADATA", errors="replace").read().split("\n\n")[0]
    files = [line.split(",")[0] for line in open(di + "/RECORD", errors="replace")]
    pyf = [f for f in files if f.endswith(".py") and not f.startswith("..")]
    loc = 0
    per_top = {}
    ev = {}
    pats = [("fastmcp", r"^\s*(from\s+fastmcp(\.[\w.]+)?\s+import\s+.*|import\s+fastmcp.*)$"),
            ("mcp.server.fastmcp.FastMCP", r"^\s*from\s+mcp\.server\.fastmcp(\.[\w.]+)?\s+import\s+.*$"),
            ("mcp.server.mcpserver.MCPServer",
             r"^\s*from\s+mcp\.server(\.mcpserver(\.[\w.]+)?)?\s+import\s+.*\bMCPServer\b.*$"),
            ("mcp.server.lowlevel.Server", r"^\s*from\s+mcp\.server(\.lowlevel(\.server)?)?\s+import\s+.*\bServer\b.*$")]
    for f in pyf:
        try:
            src = open(sp + "/" + f, errors="replace").read()
        except OSError:
            continue
        loc += src.count("\n")
        per_top[f.split("/")[0]] = per_top.get(f.split("/")[0], 0) + src.count("\n")
        for name, pat in pats:
            m = re.search(pat, src, re.M)
            if m and name not in ev:
                ev[name] = f"{f}: {m.group(0).strip()[:110]}"

    def ver(n):
        g = glob.glob(f"{sp}/{n}-[0-9]*.dist-info")
        return os.path.basename(g[0])[len(n) + 1:-10] if g else None

    high = [k for k in ev if k != "mcp.server.lowlevel.Server"]
    fw = high[0] if high else "mcp.server.lowlevel.Server"
    if "fastmcp" in ev:
        fw, fwv = "fastmcp (standalone package)", "fastmcp " + str(ver("fastmcp"))
    elif fw.startswith("mcp.server.mcpserver"):
        fw, fwv = "mcp SDK MCPServer (the FastMCP class, renamed in mcp 2.x)", "mcp " + str(ver("mcp"))
    else:
        fw, fwv = "mcp SDK FastMCP (mcp.server.fastmcp)", "mcp " + str(ver("mcp"))
    lic = re.findall(r"^License-Expression: (.*)$", meta, re.M) or \
        [c.split("::")[-1].strip() for c in re.findall(r"^Classifier: License :: (.*)$", meta, re.M)] or \
        [x.strip()[:40] for x in re.findall(r"^License: (.*)$", meta, re.M)]
    licfiles = sorted(glob.glob(di + "/licenses/**/*", recursive=True) + glob.glob(di + "/LICEN*"))
    licfiles = [f for f in licfiles if os.path.isfile(f) and re.search(r"licen|copying", os.path.basename(f), re.I)]
    urls = dict(u.split(", ", 1) for u in re.findall(r"^Project-URL: (.*)$", meta, re.M) if ", " in u)
    repo = s.get("repo_override")
    for k in ("Repository", "Source", "Source Code", "Homepage", "repository", "homepage", "Documentation"):
        if not repo and k in urls and on_github(urls[k]):
            repo = re.sub(r"(\.git)?(/issues|#readme)?$", "", urls[k])
    if not repo:
        repo = next((re.sub(r"(\.git)?(/issues)?$", "", v) for v in urls.values() if on_github(v)), None)
    version = re.search(r"^Version: (.*)$", meta, re.M).group(1)
    if not lic and licfiles:
        lic = [f"not declared in metadata -> licence file: {licence_kind(licfiles[0])}"]
    pkgdirs = sorted(per_top, key=lambda k: -per_top[k])  # largest top-level package first
    return dict(version=version, licence=(lic[0] if lic else None),
                licence_evidence=(f"{os.path.basename(licfiles[0])}: {first_line(licfiles[0])}" if licfiles
                                  else "no licence file in the wheel; metadata only"),
                framework=fw, framework_version=fwv, framework_evidence=ev, repo=repo, loc=loc,
                loc_basis=".py lines shipped in the wheel",
                # a wheel with several top-level packages/modules has no single dir: point at site-packages and
                # list its top-level names in source_top_level
                source_dir=f"{sp}/{pkgdirs[0]}" if len(pkgdirs) == 1 and os.path.isdir(f"{sp}/{pkgdirs[0]}") else sp,
                source_packages=pkgdirs)


def js_facts(s):
    up = f"{UPS}/npm/{s['dir']}"
    pd = f"{up}/node_modules/{s['package']}"
    pj = json.load(open(pd + "/package.json"))
    ev = {}
    dist_loc = 0
    for root, dirs, files in os.walk(pd):
        dirs[:] = [d for d in dirs if d != "node_modules"]
        for f in files:
            decl = f.endswith(".d.ts")  # declarations name the SDK class even when the JS is minified
            if not (f.endswith((".js", ".mjs", ".cjs")) or "." not in f or decl):
                continue
            try:
                src = open(os.path.join(root, f), errors="replace").read()
            except OSError:
                continue
            if not decl:
                dist_loc += src.count("\n")
            rel = os.path.relpath(os.path.join(root, f), pd)
            for name, pat in [("McpServer", r"\bMcpServer\b"),
                              ("Server (low-level)", r"new Server\(|sdk/server/index(\.js)?[\"']"),
                              ("import", r"""["']@modelcontextprotocol/(sdk|server)[^"']*["']""")]:
                m = re.search(pat, src)
                if m and name not in ev:
                    ev[name] = f"{rel}: {m.group(0)[:80]}"
    sdkv = None
    for n in ("sdk", "server"):
        p = f"{up}/node_modules/@modelcontextprotocol/{n}/package.json"
        if os.path.exists(p):
            sdkv = f"@modelcontextprotocol/{n} {json.load(open(p))['version']}"
            break
    if s["package"] == "@playwright/mcp":
        ev["bundled"] = "playwright-core/lib/coreBundle.js bundles @modelcontextprotocol/sdk@1.32.0 (string in bundle)"
        sdkv = "@modelcontextprotocol/sdk 1.32.0 (bundled in playwright-core)"
        fw = "TS SDK, bundled (playwright-core's MCP server; Server/McpServer not distinguishable in the bundle)"
    elif "McpServer" in ev:
        fw = "TS SDK McpServer"
    elif "Server (low-level)" in ev:
        fw = "TS SDK low-level Server"
    else:
        fw = "TS SDK (bundled; class not identified by grep)"
    if not sdkv:
        sdkv = "bundled into the package build (no separate SDK install)"
    lf = [f for f in sorted(os.listdir(pd)) if re.match(r"licen[cs]e|copying", f, re.I) and os.path.isfile(pd + "/" + f)]
    r = NPM_REPOS.get(s["package"], {})
    src = up + "/source"
    source_dir, loc, basis = pd, dist_loc, "JS lines shipped in the npm tarball (bundled where the package bundles)"
    if os.path.isdir(src + "/.git"):
        sub = src + ("/" + s["source_subdir"] if s.get("source_subdir") else "")
        if os.path.isdir(sub):
            source_dir = sub
            n = 0
            for root, dirs, files in os.walk(sub):
                dirs[:] = [d for d in dirs if d not in ("node_modules", "dist", "build", "out", ".git", "tests", "test",
                                                        "__tests__", "docs", "examples", "evals", "fixtures")]
                for f in files:
                    if f.endswith((".ts", ".tsx", ".mts", ".js", ".mjs")) and not re.search(r"\.(test|spec|d)\.", f):
                        try:
                            n += open(os.path.join(root, f), errors="replace").read().count("\n")
                        except OSError:
                            pass
            if n:
                loc, basis = n, "TS/JS source lines in source_dir, tests and build output excluded"
    lic = pj.get("license")
    if (not lic or lic.upper().startswith("SEE LICENSE")) and lf:
        lic = f"{lic or 'not declared in package.json'} -> licence file: {licence_kind(pd + '/' + lf[0])}"
    return dict(version=pj["version"], licence=lic,
                licence_evidence=(f"{lf[0]}: {first_line(pd + '/' + lf[0])}" if lf
                                  else "no licence file in the tarball; package.json only"),
                framework=fw, framework_version=sdkv, framework_evidence=ev,
                repo=s.get("repo_override") or r.get("repo") or None, loc=loc, loc_basis=basis, source_dir=source_dir,
                source_ref=r.get("checked_out"))


FACTS_ONLY = "--facts-only" in sys.argv  # refresh measured metadata, keep the saved probe results


def build(s):
    if FACTS_ONLY:
        old = {x["id"]: x for n in ("servers.json", "spares.json") for x in json.load(open(f"{MAN}/{n}"))}[s["id"]]
        pr = old["probe"]
        summary = dict(init=pr["initialize_ok"], init_s=pr["init_seconds"], proto=pr["negotiated_protocol"],
                       server=pr["server_info"], tools=old["tools"],
                       **{k: ("ERR" if m in old["unsupported_list_methods"] else old[j]) for k, m, j in (
                           ("resources", "resources/list", "resources"),
                           ("templates", "resources/templates/list", "resource_templates"),
                           ("prompts", "prompts/list", "prompts"))})
        calls = dict(results=[(r["tool"], r["result"]) for r in pr["smoke"]])
    else:
        summary, calls = run_probe(s)
    f = py_facts(s) if s["ecosystem"] == "pypi" else js_facts(s)
    up = f"{UPS}/{s['ecosystem']}/{s['dir']}"
    d = DL[s["ecosystem"]][s["package"]]
    notes = s["notes"]
    if s.get("install_constraint"):
        notes = (notes + " " if notes else "") + f"Install constraint beyond the pin: {s['install_constraint']}."

    def count(k):
        v = summary.get(k)
        return v if isinstance(v, int) else 0

    e = dict(
        id=s["id"], ecosystem=s["ecosystem"], package=s["package"], version=f["version"], rank=s["rank"],
        downloads_month=d["downloads_month"], downloads_source=d["source"], downloads_fetched=DATE,
        repo=f["repo"], licence=f["licence"], licence_evidence=f["licence_evidence"],
        framework=f["framework"], framework_version=f["framework_version"], framework_evidence=f["framework_evidence"],
        entry=dict(command=up + "/" + s["command"], args=s["args"], env=full_env(s), cwd=s["cwd"]),
        upstream_dir=up, source_dir=f["source_dir"],
        tools=summary.get("tools", []), resources=count("resources"), resource_templates=count("templates"),
        prompts=count("prompts"),
        unsupported_list_methods=[m for m, k in (("resources/list", "resources"),
                                                 ("resources/templates/list", "templates"), ("prompts/list", "prompts"))
                                  if summary.get(k) == "ERR"],
        keyless_notes=s["keyless_notes"], loc=f["loc"], loc_basis=f["loc_basis"], notes=notes,
        probe=dict(file=f"probe/{s['id']}.jsonl", smoke_file=f"probe/{s['id']}.call.jsonl",
                   initialize_ok=bool(summary.get("init")), init_seconds=summary.get("init_s"),
                   negotiated_protocol=summary.get("proto"), server_info=summary.get("server"),
                   smoke=[dict(tool=t, result=r[:160]) for t, r in calls.get("results", [])]),
    )
    for k in ("downloads_other",):
        if d.get(k):
            e[k] = d[k]
    if f.get("source_ref"):
        e["source_ref"] = f["source_ref"]
    if f.get("source_packages") and len(f["source_packages"]) > 1:
        e["source_top_level"] = f["source_packages"]  # what inside source_dir belongs to this distribution
    return s, e


def main():
    want = {a for a in sys.argv[1:] if not a.startswith("--")}
    todo = [s for s in SERVERS if not want or s["id"] in want]
    os.makedirs(PROBE, exist_ok=True)
    done = {}
    with cf.ThreadPoolExecutor(3) as ex:
        for s, e in ex.map(build, todo):
            done[s["id"]] = e
            ok = e["probe"]["initialize_ok"] and all(r["result"].startswith("OK") for r in e["probe"]["smoke"])
            print(("ok   " if ok else "CHECK"), s["id"], e["version"], "tools", len(e["tools"]),
                  [r["tool"] + ":" + r["result"][:25] for r in e["probe"]["smoke"] if not r["result"].startswith("OK")])
    for name, spare in (("servers.json", False), ("spares.json", True)):
        path = f"{MAN}/{name}"
        old = {x["id"]: x for x in json.load(open(path))} if os.path.exists(path) else {}
        rows = [done.get(s["id"]) or old.get(s["id"]) for s in SERVERS if s["spare"] == spare]
        rows = [r for r in rows if r]
        json.dump(rows, open(path, "w"), indent=1, ensure_ascii=False)
        open(path, "a").write("\n")
        print(name, len(rows), "entries")


if __name__ == "__main__":
    main()
