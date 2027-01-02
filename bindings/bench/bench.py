#!/usr/bin/env python3
"""Runs the benchmark matrix and writes results/latest.json and results/latest.md.

Use run.sh, which builds everything this needs first. Standard library only.

Every timed step holds the machine-wide lock exclusively, so builds running
elsewhere on the machine wait. The lock is taken once per cell (one stack at one
concurrency: all of its runs, about a minute in a full pass) and given back
between cells. Taking it once per run starves behind a busy build queue.
"""
import argparse
import contextlib
import datetime
import fcntl
import json
import os
import platform
import resource
import shutil
import socket
import statistics
import subprocess
import sys
import time

BENCH = os.path.dirname(os.path.abspath(__file__))
BINDINGS = os.path.dirname(BENCH)
ENVS = os.path.join(BENCH, ".envs")
RESULTS = os.path.join(BENCH, "results")
TARGET = os.path.join(BINDINGS, "target", "release")
LOAD = os.path.join(TARGET, "tm-load")
LOCK = os.environ.get("TM_CPU_LOCK", "/tmp/tm-cpu.lock")
LOGS = os.environ.get("TM_BENCH_LOGS", os.path.join(ENVS, "logs"))
BASE_PORT = int(os.environ.get("TM_BENCH_PORT", "8200"))
CLK_TCK = os.sysconf("SC_CLK_TCK")

GOAL_RATIO, GOAL_READY_MS, GOAL_IDLE_MB = 10.0, 100.0, 35.0


def py(env):
    return os.path.join(ENVS, env, "bin", "python")


def site_packages(env):
    lib = os.path.join(ENVS, env, "lib")
    return os.path.join(lib, sorted(os.listdir(lib))[0], "site-packages")


def stacks():
    """The servers under test. `{port}` is filled in per start."""
    servers = os.path.join(BENCH, "servers")
    tower_echo = os.path.join(BINDINGS, "python", "examples", "echo.py")
    node_dir = os.path.join(ENVS, "node-sdk")
    tower_node = os.path.join(BINDINGS, "node", "examples", "echo.mjs")
    return [
        {
            "id": "tower-mcp-python",
            "label": "tower-mcp (Python)",
            "http": [py("tower"), tower_echo, "http", "{port}"],
            "stdio": [py("tower"), tower_echo, "stdio"],
            "mixed": [py("tower"), os.path.join(servers, "tower_mixed.py"), "http", "{port}"],
            "bare": [py("tower"), "-c", "pass"],
            "import": [py("tower"), "-c", "import tower_mcp"],
            "size": lambda: site_packages("tower"),
        },
        {
            "id": "fastmcp",
            "label": "FastMCP",
            "http": [py("fastmcp"), os.path.join(servers, "fastmcp_echo.py"), "http", "{port}"],
            "stdio": [py("fastmcp"), os.path.join(servers, "fastmcp_echo.py"), "stdio"],
            "mixed": [py("fastmcp"), os.path.join(servers, "fastmcp_mixed.py"), "http", "{port}"],
            "bare": [py("fastmcp"), "-c", "pass"],
            "import": [py("fastmcp"), "-c", "from fastmcp import FastMCP"],
            "size": lambda: site_packages("fastmcp"),
        },
        {
            "id": "mcp",
            "label": "mcp (official Python SDK, MCPServer)",
            "http": [py("mcp"), os.path.join(servers, "mcp_echo.py"), "http", "{port}"],
            "stdio": [py("mcp"), os.path.join(servers, "mcp_echo.py"), "stdio"],
            "mixed": [py("mcp"), os.path.join(servers, "mcp_mixed.py"), "http", "{port}"],
            "bare": [py("mcp"), "-c", "pass"],
            "import": [py("mcp"), "-c", "from mcp.server.mcpserver import MCPServer"],
            "size": lambda: site_packages("mcp"),
        },
        {
            "id": "tower-mcp-node",
            "label": "tower-mcp (Node)",
            "optional": tower_node,
            "http": ["node", tower_node, "http", "{port}"],
            "stdio": ["node", tower_node, "stdio"],
            "mixed": ["node", os.path.join(BINDINGS, "node", "examples", "mixed.mjs"), "http", "{port}"],
            "bare": ["node", "-e", "0"],
            "size": lambda: None,
        },
        {
            "id": "node-sdk",
            "label": "@modelcontextprotocol/sdk (Node)",
            "http": ["node", os.path.join(node_dir, "node_sdk_echo.mjs"), "http", "{port}"],
            "stdio": ["node", os.path.join(node_dir, "node_sdk_echo.mjs"), "stdio"],
            "mixed": ["node", os.path.join(node_dir, "node_sdk_mixed.mjs"), "http", "{port}"],
            "bare": ["node", "-e", "0"],
            "import": ["node", "--input-type=module", "-e",
                       "import '@modelcontextprotocol/sdk/server/mcp.js';"
                       "import '@modelcontextprotocol/sdk/server/streamableHttp.js';"
                       "import '@modelcontextprotocol/sdk/server/express.js'"],
            "import_cwd": node_dir,
            "size": lambda: os.path.join(node_dir, "node_modules"),
        },
        {
            "id": "native-rust",
            "label": "tower-mcp native Rust (reference)",
            "http": [os.path.join(TARGET, "tm-native-echo"), "http", "{port}"],
            "stdio": [os.path.join(TARGET, "tm-native-echo"), "stdio"],
            "size": lambda: os.path.join(TARGET, "tm-native-echo"),
        },
        {
            # Not an MCP server: canned replies, no protocol work. What the
            # load client and the loopback can carry on this machine.
            "id": "null",
            "label": "null server (load client's ceiling)",
            "http": [os.path.join(TARGET, "tm-native-echo"), "null", "{port}"],
            "size": lambda: None,
        },
    ]


# ---------------------------------------------------------------------------
# Process helpers
# ---------------------------------------------------------------------------

def tree(pid):
    """`pid` and every descendant that is alive."""
    children = {}
    for entry in os.listdir("/proc"):
        if not entry.isdigit():
            continue
        try:
            with open(f"/proc/{entry}/stat") as f:
                fields = f.read().rsplit(")", 1)[1].split()
        except OSError:
            continue
        children.setdefault(int(fields[1]), []).append(int(entry))
    found, queue = [], [pid]
    while queue:
        p = queue.pop()
        found.append(p)
        queue.extend(children.get(p, []))
    return found


def rss_kb(pid):
    """VmRSS summed over the process tree, and its thread count."""
    total, threads = 0, 0
    for p in tree(pid):
        try:
            with open(f"/proc/{p}/status") as f:
                for line in f:
                    if line.startswith("VmRSS:"):
                        total += int(line.split()[1])
                    elif line.startswith("Threads:"):
                        threads += int(line.split()[1])
        except OSError:
            pass
    return total, threads


def cpu_seconds(pid):
    total = 0
    for p in tree(pid):
        try:
            with open(f"/proc/{p}/stat") as f:
                fields = f.read().rsplit(")", 1)[1].split()
            total += int(fields[11]) + int(fields[12])
        except OSError:
            pass
    return total / CLK_TCK


class ServerProcess:
    def __init__(self, name, command, port):
        os.makedirs(LOGS, exist_ok=True)
        self.log = os.path.join(LOGS, f"{name}.log")
        self.port = port
        # Otherwise the numbers would be those of whatever already listens there.
        try:
            socket.create_connection(("127.0.0.1", port), timeout=0.2).close()
            sys.exit(f"port {port} is already in use; set TM_BENCH_PORT to a free range")
        except OSError:
            pass
        with open(self.log, "w") as log:
            self.proc = subprocess.Popen(
                [a.replace("{port}", str(port)) for a in command],
                stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True)

    def wait_listening(self, timeout=30.0):
        """True once the port accepts. No request is sent, so the server stays idle."""
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if self.proc.poll() is not None:
                return False
            try:
                socket.create_connection(("127.0.0.1", self.port), timeout=0.2).close()
                return True
            except OSError:
                time.sleep(0.01)
        return False

    def stop(self):
        if self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()

    def tail(self):
        try:
            with open(self.log) as f:
                return f.read()[-600:]
        except OSError:
            return ""


@contextlib.contextmanager
def exclusive():
    """Hold the machine-wide lock; the same lock `flock -x` takes."""
    with open(LOCK, "a") as f:
        fcntl.flock(f, fcntl.LOCK_EX)
        try:
            yield
        finally:
            fcntl.flock(f, fcntl.LOCK_UN)


def load(*args):
    """Run the load client. Call with the lock held."""
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    out = subprocess.run([LOAD, *args], capture_output=True, text=True).stdout
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    cpu = (after.ru_utime - before.ru_utime) + (after.ru_stime - before.ru_stime)
    try:
        result = json.loads(out.strip().splitlines()[-1])
    except (ValueError, IndexError):
        result = {"error": f"tm-load printed {out[-300:]!r}"}
    result["client_cpu_s"] = round(cpu, 2)
    return result


def spread(values):
    return {"median": statistics.median(values), "min": min(values), "max": max(values)}


# ---------------------------------------------------------------------------
# Measurements
# ---------------------------------------------------------------------------

def fresh_starts(command, runs, cwd=None):
    """Wall time of a process that starts, runs `command` and exits: median of `runs`."""
    times = []
    with exclusive():
        for _ in range(runs):
            started = time.perf_counter()
            code = subprocess.run(command, cwd=cwd, stdout=subprocess.DEVNULL,
                                  stderr=subprocess.DEVNULL).returncode
            if code != 0:
                return {"error": f"exit code {code}"}
            times.append(round((time.perf_counter() - started) * 1000, 1))
    return {"median_ms": statistics.median(times), "runs_ms": times}


def http_cells(stack, key, port, profile, cells, runs, duration, warmup, log):
    """Start the stack's server once and run every (concurrency x runs) cell against it."""
    server = ServerProcess(f"{stack['id']}-{profile}", stack[key], port)
    out = {}
    try:
        if not server.wait_listening():
            return {"error": "the server did not start", "log": server.tail()}
        time.sleep(1.0)
        idle, threads = rss_kb(server.proc.pid)
        out["idle_rss_kb"], out["idle_threads"] = idle, threads
        url = f"http://127.0.0.1:{port}/mcp"
        out["cells"] = {}
        for concurrency in cells:
            results = []
            with exclusive():
                for _ in range(runs):
                    if "error" in (results[-1] if results else {}):
                        break
                    cpu_before = cpu_seconds(server.proc.pid)
                    result = load("http", "--url", url, "--profile", profile,
                                  "--concurrency", str(concurrency),
                                  "--duration", str(duration), "--warmup", str(warmup))
                    window = duration + warmup
                    result["server_cpu_cores"] = round((cpu_seconds(server.proc.pid) - cpu_before) / window, 2)
                    result["client_cpu_cores"] = round(result.pop("client_cpu_s") / window, 2)
                    results.append(result)
                    log(f"    {profile} c={concurrency}: "
                        + (result.get("error") or f"{result['req_per_s']:.0f} req/s, p50 {result['p50_ms']} ms, "
                           f"p99 {result['p99_ms']} ms, errors {result['errors']}, "
                           f"server {result['server_cpu_cores']} cores, client {result['client_cpu_cores']} cores"))
            cell = {"runs": results}
            good = [r for r in results if "error" not in r]
            if good and len(good) == len(results):
                cell["req_per_s"] = spread([r["req_per_s"] for r in good])
                cell["p50_ms"] = spread([r["p50_ms"] for r in good])
                cell["p99_ms"] = spread([r["p99_ms"] for r in good])
                cell["errors"] = sum(r["errors"] for r in good)
                cell["server_cpu_cores"] = statistics.median(r["server_cpu_cores"] for r in good)
                cell["client_cpu_cores"] = statistics.median(r["client_cpu_cores"] for r in good)
            else:
                cell["error"] = next(r["error"] for r in results if "error" in r)
            out["cells"][str(concurrency)] = cell
        time.sleep(1.0)
        out["after_load_rss_kb"], out["after_load_threads"] = rss_kb(server.proc.pid)
    finally:
        server.stop()
    return out


def du(path):
    if path is None or not os.path.exists(path):
        return None
    return int(subprocess.run(["du", "-sb", path], capture_output=True, text=True).stdout.split()[0])


def measure(stack, index, opts, log):
    port = BASE_PORT + index * 2
    result = {"label": stack["label"]}
    if "optional" in stack and not os.path.exists(stack["optional"]):
        result["status"] = "not built yet"
        return result

    log("  time to ready")
    url = f"http://127.0.0.1:{port}/mcp"
    command = [a.replace("{port}", str(port)) for a in stack["http"]]
    with exclusive():
        ready = load("ready", "--url", url, "--runs", "5", "--timeout", "30", "--", *command)
    ready.pop("client_cpu_s", None)
    result["ready"] = ready
    if "error" in ready:
        if "optional" in stack:
            return {"label": stack["label"], "status": "not built yet", "detail": ready["error"]}
        log(f"    FAILED: {ready['error']}")
    else:
        log(f"    {ready['ready_ms_median']} ms")

    if "import" in stack:
        result["bare_start"] = fresh_starts(stack["bare"], 5)
        result["import"] = fresh_starts(stack["import"], 5, cwd=stack.get("import_cwd"))
        log(f"  import {result['import'].get('median_ms')} ms (bare interpreter "
            f"{result['bare_start'].get('median_ms')} ms)")

    log("  streamable HTTP")
    result["http"] = http_cells(stack, "http", port, "echo", (1, 32),
                                opts.runs, opts.duration, opts.warmup, log)

    result["install_bytes"] = du(stack["size"]())
    if "stdio" not in stack:
        return result
    log("  stdio")
    with exclusive():
        attempts = [load("stdio", "--calls", str(opts.stdio_calls), "--", *stack["stdio"])
                    for _ in range(opts.stdio_runs)]
    failed = [a for a in attempts if "error" in a]
    if failed:
        stdio = failed[0]
    else:
        # The run with the median rate stands for the cell.
        attempts.sort(key=lambda a: a["req_per_s"])
        stdio = attempts[len(attempts) // 2]
        stdio["runs_req_per_s"] = [a["req_per_s"] for a in attempts]
    stdio.pop("client_cpu_s", None)
    result["stdio"] = stdio
    log("    " + (stdio.get("error") or f"{stdio['req_per_s']:.0f} req/s, p50 {stdio['p50_ms']} ms, "
                  f"p99 {stdio['p99_ms']} ms, errors {stdio['errors']}"))
    return result


# ---------------------------------------------------------------------------
# Environment
# ---------------------------------------------------------------------------

def run_text(command, cwd=None):
    try:
        return subprocess.run(command, capture_output=True, text=True, cwd=cwd).stdout.strip()
    except OSError:
        return ""


def freeze(env):
    listing = run_text(["uv", "pip", "freeze", "-p", py(env)]) or run_text([py(env), "-m", "pip", "freeze"])
    return dict(line.split("==", 1) for line in listing.splitlines() if "==" in line)


def python_version():
    """The interpreter of every Python stack; they must be the same one."""
    found = {env: run_text([py(env), "-V"]) for env in ("tower", "fastmcp", "mcp")}
    if len(set(found.values())) != 1:
        sys.exit(f"the Python stacks run different interpreters, so their numbers would not compare: {found}")
    return found["tower"]


def machine():
    model = ""
    with open("/proc/cpuinfo") as f:
        for line in f:
            if line.startswith("model name"):
                model = line.split(":", 1)[1].strip()
                break
    with open("/proc/meminfo") as f:
        mem_kb = int(f.readline().split()[1])
    return {
        "cpu": model,
        "cores": os.cpu_count(),
        "memory_mb": mem_kb // 1024,
        "kernel": platform.release(),
        "python": python_version(),
        "node": run_text(["node", "-v"]),
        "rustc": run_text(["rustc", "-V"]),
        "date_utc": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d %H:%M:%S"),
        "git_commit": run_text(["git", "rev-parse", "--short", "HEAD"], cwd=BINDINGS),
        "git_dirty": bool(run_text(["git", "status", "--porcelain", "--", "."], cwd=BINDINGS)),
    }


def versions():
    out = {}
    for env, names in (("fastmcp", ("fastmcp", "mcp", "pydantic", "starlette", "uvicorn")),
                       ("mcp", ("mcp", "pydantic", "starlette", "uvicorn")),
                       ("tower", ("tower-mcp",))):
        frozen = {k.lower().replace("_", "-"): v for k, v in freeze(env).items()}
        out[env] = {n: frozen.get(n) for n in names}
    # A wheel installed from a file is not listed as name==version.
    out["tower"]["tower-mcp"] = run_text(
        [py("tower"), "-c", "from importlib.metadata import version; print(version('tower-mcp'))"])
    node = {}
    for name in ("@modelcontextprotocol/sdk", "express", "zod"):
        try:
            with open(os.path.join(ENVS, "node-sdk", "node_modules", name, "package.json")) as f:
                node[name] = json.load(f)["version"]
        except OSError:
            node[name] = None
    out["node-sdk"] = node
    out["engine"] = run_text([py("tower"), "-c", "import tower_mcp._native as n; print(n.ENGINE_VERSION)"])
    wheels = os.path.join(ENVS, "wheels")
    if os.path.isdir(wheels):
        out["wheel"] = {w: os.path.getsize(os.path.join(wheels, w)) for w in sorted(os.listdir(wheels))}
    return out


# ---------------------------------------------------------------------------
# Report
# ---------------------------------------------------------------------------

def fmt_rate(cell):
    if cell is None:
        return "-"
    if "error" in cell:
        return "FAILED"
    r = cell["req_per_s"]
    text = f"{r['median']:,.0f}"
    if r["min"] != r["max"]:
        text += f" ({r['min']:,.0f}-{r['max']:,.0f})"
    if cell.get("errors"):
        text += f" [{cell['errors']} errors]"
    return text


def fmt_lat(cell):
    if cell is None or "error" in cell:
        return "-"
    return f"{cell['p50_ms']['median']:.2f} / {cell['p99_ms']['median']:.2f}"


def mb(kb):
    if kb == 0:
        return "server gone"
    return "-" if kb is None else f"{kb / 1024:.1f}"


def goals(data):
    """The three numeric targets, judged on this run's numbers only."""
    stacks_ = data["stacks"]

    def rate(stack):
        try:
            return stacks_[stack]["http"]["cells"]["32"]["req_per_s"]["median"]
        except (KeyError, TypeError):
            return None

    out = {}
    tower, fast = rate("tower-mcp-python"), rate("fastmcp")
    if tower and fast:
        ratio = tower / fast
        out["http_c32_vs_fastmcp"] = {"target": f">= {GOAL_RATIO:.0f}x", "measured": round(ratio, 2),
                                      "met": ratio >= GOAL_RATIO}
    t = stacks_.get("tower-mcp-python", {})
    ready = t.get("ready", {}).get("ready_ms_median")
    if ready is not None:
        out["import_to_ready_ms"] = {"target": f"< {GOAL_READY_MS:.0f}", "measured": ready,
                                     "met": ready < GOAL_READY_MS}
    idle = t.get("http", {}).get("idle_rss_kb")
    if idle is not None:
        out["idle_rss_mb"] = {"target": f"< {GOAL_IDLE_MB:.0f}", "measured": round(idle / 1024, 1),
                              "met": idle / 1024 < GOAL_IDLE_MB}
    return out


def markdown(data):
    m, cfg = data["machine"], data["config"]
    lines = [
        "# tower-mcp bindings benchmark",
        "",
        f"{'Quick pass' if cfg['quick'] else 'Full pass'}: {cfg['runs']} run(s) of {cfg['duration']} s per HTTP cell "
        f"(after {cfg['warmup']} s warm-up), {cfg['stdio_calls']} sequential stdio calls "
        f"(the median of {cfg.get('stdio_runs', 1)} such run(s)). "
        "Cells show the median, with min-max of the runs in brackets.",
        "",
        f"- Machine: {m['cpu']}, {m['cores']} cores, {m['memory_mb']} MB, Linux {m['kernel']}",
        f"- {m['python']}, Node {m['node']}, {m['rustc']}",
        f"- {m['date_utc']} UTC, commit {m['git_commit']}{' + uncommitted changes' if m['git_dirty'] else ''}"
        + "".join(f"; {', '.join(r['stacks'])} measured again at {r['date_utc']}" for r in m.get("reruns", [])),
        "- Versions: " + "; ".join(
            f"{env}: " + ", ".join(f"{k} {v}" for k, v in vs.items())
            for env, vs in data["versions"].items() if isinstance(vs, dict) and env != "wheel")
        + f"; engine tower-mcp {data['versions'].get('engine')}",
        "",
        "One server process per stack, default settings, one tool `echo(text) -> str`. The load client "
        "(`tm-load`, Rust) and the server share this machine's cores.",
        "",
        "## tools/call echo",
        "",
        "| Stack | HTTP c=1 req/s | p50 / p99 ms | HTTP c=32 req/s | p50 / p99 ms | stdio req/s | p50 / p99 ms |",
        "|---|---:|---:|---:|---:|---:|---:|",
    ]
    for s in data["stacks"].values():
        if s.get("status"):
            lines.append(f"| {s['label']} | {s['status']} | | | | | |")
            continue
        cells = s.get("http", {}).get("cells", {})
        stdio = s.get("stdio")
        if stdio is None:
            stdio_rate = stdio_lat = "-"
        else:
            stdio_rate = "FAILED" if "error" in stdio else f"{stdio['req_per_s']:,.0f}" + (
                f" ({min(stdio['runs_req_per_s']):,.0f}-{max(stdio['runs_req_per_s']):,.0f})"
                if len(stdio.get("runs_req_per_s", [])) > 1 else "") + (
                f" [{stdio['errors']} errors]" if stdio["errors"] else "")
            stdio_lat = "-" if "error" in stdio else f"{stdio['p50_ms']:.2f} / {stdio['p99_ms']:.2f}"
        failed = "FAILED" if "error" in s.get("http", {}) else None
        lines.append(f"| {s['label']} | {failed or fmt_rate(cells.get('1'))} | {fmt_lat(cells.get('1'))} | "
                     f"{failed or fmt_rate(cells.get('32'))} | {fmt_lat(cells.get('32'))} | {stdio_rate} | {stdio_lat} |")
    lines += [
        "",
        "## Start-up, memory, size",
        "",
        "| Stack | spawn to `initialize` answered, ms | import, ms (bare interpreter) | idle RSS, MB | RSS after load, MB | installed size, MB |",
        "|---|---:|---:|---:|---:|---:|",
    ]
    for s in data["stacks"].values():
        if s.get("status"):
            lines.append(f"| {s['label']} | {s['status']} | | | | |")
            continue
        ready = s.get("ready", {})
        ready_text = "FAILED" if "error" in ready else f"{ready['ready_ms_median']:.0f} ({min(ready['ready_ms']):.0f}-{max(ready['ready_ms']):.0f})"
        imp = "-"
        if "import" in s and "error" not in s["import"]:
            imp = f"{s['import']['median_ms']:.0f} ({s['bare_start'].get('median_ms', 0):.0f})"
        http = s.get("http", {})
        size = s.get("install_bytes")
        lines.append(f"| {s['label']} | {ready_text} | {imp} | {mb(http.get('idle_rss_kb'))} | "
                     f"{mb(http.get('after_load_rss_kb'))} | {'-' if size is None else f'{size / 1e6:.1f}'} |")
    lines += [
        "",
        "Spawn to ready is the median of 5 fresh starts, from process spawn until the HTTP port has answered "
        "`initialize`. Import is the wall time of a fresh interpreter that imports the package and exits "
        "(median of 5); the bare interpreter's own start is in brackets. RSS is `VmRSS` summed over the "
        "server's process tree, 1 s after the port opens and before any request, and again after all HTTP "
        "runs. Installed size is `du -sb` of the environment's site-packages or node_modules (for the "
        "native server, the binary).",
        "",
        "## Targets",
        "",
        "| Target | Wanted | Measured | Met |",
        "|---|---|---|---|",
    ]
    names = {"http_c32_vs_fastmcp": "tower-mcp (Python) vs FastMCP, HTTP req/s at concurrency 32",
             "import_to_ready_ms": "tower-mcp (Python) spawn to ready, ms",
             "idle_rss_mb": "tower-mcp (Python) idle RSS, MB"}
    for key, g in data.get("goals", {}).items():
        lines.append(f"| {names[key]} | {g['target']} | {g['measured']} | {'yes' if g['met'] else 'NO'} |")

    lines += ["", "## Is the load client the limit?", ""]
    rows = []
    for s in data["stacks"].values():
        cell = s.get("http", {}).get("cells", {}).get("32")
        if cell and "error" not in cell:
            rows.append(f"| {s['label']} | {cell['req_per_s']['median']:,.0f} | {cell['server_cpu_cores']} | {cell['client_cpu_cores']} |")
    lines += ["The null server answers every POST with a canned reply and does no protocol work, so its row is "
              "what the load client and this machine's loopback can carry. CPU used at concurrency 32, in "
              "cores, by the server's process tree and by the load client:", "",
              "| Stack | req/s | server cores | client cores |", "|---|---:|---:|---:|", *rows, ""]

    if data.get("mixed"):
        lines += [
            "## Mixed profile",
            "",
            "Per worker: one session, one open GET event stream, and a 10-step cycle of 4 `tools/call echo`, "
            "2 `tools/list`, 2 `resources/read`, 1 templated `resources/read`, and 1 `tools/call slow` "
            "(3 steps of 2 ms, progress after each). Not a tuning target.",
            "",
            "| Stack | c | ops/s | p50 / p99 ms | slow call p50 / p99 ms | errors | GET streams open | progress seen / expected |",
            "|---|---:|---:|---:|---:|---:|---:|---:|",
        ]
        for sid, m_ in data["mixed"].items():
            label = data["stacks"][sid]["label"]
            if "error" in m_:
                lines.append(f"| {label} | | FAILED: {m_['error']} | | | | | |")
                continue
            for c, cell in m_["cells"].items():
                if "error" in cell:
                    lines.append(f"| {label} | {c} | FAILED: {cell['error'][:80]} | | | | | |")
                    continue
                last = cell["runs"][-1]
                slow = last["ops"]["tools/call slow (progress)"]
                seen = last["progress_on_post_stream"] + last["progress_on_get_stream"]
                lines.append(
                    f"| {label} | {c} | {fmt_rate(cell)} | {fmt_lat(cell)} | {slow['p50_ms']:.2f} / {slow['p99_ms']:.2f} | "
                    f"{cell['errors']} | {last['sse_streams_open_at_end']} of {last['concurrency']} | "
                    f"{seen} / {last['progress_expected_min']} |")
        lines.append("")
    return "\n".join(lines) + "\n"


def write(data, name):
    os.makedirs(RESULTS, exist_ok=True)
    data["goals"] = goals(data)
    for stem in (name, "latest"):
        with open(os.path.join(RESULTS, f"{stem}.json"), "w") as f:
            json.dump(data, f, indent=1)
            f.write("\n")
        with open(os.path.join(RESULTS, f"{stem}.md"), "w") as f:
            f.write(markdown(data))


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--quick", action="store_true", help="1 run of 5 s per cell instead of 5 runs of 10 s")
    parser.add_argument("--only", help="comma-separated stack ids: measure these again and keep the other "
                        "stacks' numbers from the last pass of the same kind (`--only none` only rewrites the report)")
    parser.add_argument("--skip-mixed", action="store_true")
    parser.add_argument("--runs", type=int)
    parser.add_argument("--duration", type=float)
    opts = parser.parse_args()
    opts.runs = opts.runs or (1 if opts.quick else 5)
    opts.duration = opts.duration or (5.0 if opts.quick else 10.0)
    opts.warmup = 1.0
    opts.stdio_calls = 3000
    opts.stdio_runs = 1 if opts.quick else 3

    def log(text):
        print(text, file=sys.stderr, flush=True)

    name = "quick" if opts.quick else "full"
    data = {
        "machine": machine(),
        "versions": versions(),
        "config": {"quick": opts.quick, "runs": opts.runs, "duration": opts.duration,
                   "warmup": opts.warmup, "stdio_calls": opts.stdio_calls,
                   "stdio_runs": opts.stdio_runs},
        "stacks": {},
        "mixed": {},
    }
    selected = [(i, s) for i, s in enumerate(stacks()) if not opts.only or s["id"] in opts.only.split(",")]
    previous = os.path.join(RESULTS, f"{name}.json")
    if opts.only and os.path.exists(previous):
        # Re-measuring some stacks keeps the others' numbers, and says so.
        with open(previous) as f:
            old = json.load(f)
        if all(old["config"].get(k) == data["config"][k] for k in ("quick", "runs", "duration", "warmup")):
            rerun = {"stacks": [s["id"] for _, s in selected], "date_utc": data["machine"]["date_utc"]}
            data["machine"] = old["machine"]
            if selected:  # none selected: only write the report again
                data["machine"].setdefault("reruns", []).append(rerun)
            data["stacks"], data["mixed"] = old["stacks"], old.get("mixed", {})
    for index, stack in selected:
        log(f"{stack['label']}")
        data["stacks"][stack["id"]] = measure(stack, index, opts, log)
        write(data, name)
    if not opts.skip_mixed:
        for index, stack in selected:
            if "mixed" not in stack:
                continue
            log(f"{stack['label']}: mixed profile")
            data["mixed"][stack["id"]] = http_cells(
                stack, "mixed", BASE_PORT + index * 2 + 1, "mixed", (1, 32),
                min(opts.runs, 3), opts.duration, opts.warmup, log)
            write(data, name)
    write(data, name)
    log(f"wrote {os.path.join(RESULTS, 'latest.md')}")
    print(markdown(data))


if __name__ == "__main__":
    main()
