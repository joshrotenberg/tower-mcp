"""Which build of the tower-mcp binding a server really ran on.

A port's result says nothing about the current binding if the port loaded an older copy of it (a
copied package in a generated tree, a wheel installed into a venv some builds ago). So `replay`
looks at the running server before it stops it: the native module mapped into its processes
(`/proc/<pid>/maps`) is hashed, together with the package files next to it, and `report.py`
compares that with what the tree would build today.
"""

import hashlib
import json
import os
import re
import zipfile

NODE_ADDON = re.compile(r"^tower-mcp\.[A-Za-z0-9_-]+\.node$")
PYTHON_NATIVE = re.compile(r"^_native\.[A-Za-z0-9_.-]*(so|pyd|dylib)$")
_SKIP = ("__pycache__",)


def _sha(chunks):
    digest = hashlib.sha256()
    for chunk in chunks:
        digest.update(chunk)
    return digest.hexdigest()


def file_sha256(path):
    with open(path, "rb") as fh:
        return _sha(iter(lambda: fh.read(1 << 20), b""))


def _tree_sha(files):
    """sha256 over (relative name, content) pairs, in name order."""
    def chunks():
        for name, read in sorted(files, key=lambda pair: pair[0]):
            yield name.encode() + b"\0"
            yield read()
            yield b"\0"
    return _sha(chunks())


def _reader(path):
    def read():
        with open(path, "rb") as fh:
            return fh.read()
    return read


def kind_of(path):
    """`node` or `python` if `path` is the binding's native module, else None."""
    name = os.path.basename(path)
    if NODE_ADDON.match(name):
        return "node"
    if PYTHON_NATIVE.match(name) and os.path.basename(os.path.dirname(path)) == "tower_mcp":
        return "python"
    return None


def node_package_sha256(directory):
    """The files `bindings/node` publishes (package.json `files`, and package.json), as they are in `directory`."""
    with open(os.path.join(directory, "package.json"), encoding="utf-8") as fh:
        names = sorted({*json.load(fh).get("files", []), "package.json"})
    present = [n for n in names if os.path.isfile(os.path.join(directory, n))]
    return _tree_sha([(n, _reader(os.path.join(directory, n))) for n in present]), len(present)


def _python_member(name):
    parts = name.split("/")
    return not (any(p in _SKIP for p in parts) or name.endswith((".pyc", ".pyo")) or PYTHON_NATIVE.match(parts[-1]))


def python_package_sha256(directory):
    """Every file of the `tower_mcp` package in `directory` except the native module and byte-code."""
    files = []
    for base, dirs, names in os.walk(directory):
        dirs[:] = sorted(d for d in dirs if d not in _SKIP)
        for name in names:
            rel = os.path.relpath(os.path.join(base, name), directory).replace(os.sep, "/")
            if _python_member(rel):
                files.append((rel, _reader(os.path.join(base, name))))
    return _tree_sha(files), len(files)


def describe(path):
    """{"kind", "path", "nativeSha256", "packageSha256", "packageFiles"} for a native module on disk."""
    kind = kind_of(path)
    out = {"kind": kind, "path": path}
    try:
        out["nativeSha256"] = file_sha256(path)
        directory = os.path.dirname(path)
        digest, count = node_package_sha256(directory) if kind == "node" else python_package_sha256(directory)
        out["packageSha256"], out["packageFiles"] = digest, count
    except (OSError, ValueError) as exc:
        out["error"] = f"{type(exc).__name__}: {exc}"
    return out


def _session_of(pid):
    try:
        with open(f"/proc/{pid}/stat", encoding="utf-8", errors="replace") as fh:
            # pid (comm) state ppid pgrp session ...; comm may hold spaces and brackets.
            return int(fh.read().rsplit(")", 1)[1].split()[3])
    except (OSError, ValueError, IndexError):
        return None


def loaded(pid):
    """What the server started as process `pid` has loaded of the binding, in it and in every
    process of its session (the harness starts each server in a session of its own, so a wrapper
    script's children are found too).

    Returns {"loaded": [describe(...), ...]}; or {"unavailable": reason} where the platform has
    no /proc to ask."""
    if not os.path.isdir("/proc/self") or not os.path.exists("/proc/self/maps"):
        return {"unavailable": "no /proc on this platform: the loaded binding cannot be identified"}
    paths = set()
    for name in os.listdir("/proc"):
        if not name.isdigit() or (int(name) != pid and _session_of(name) != pid):
            continue
        try:
            with open(f"/proc/{name}/maps", encoding="utf-8", errors="replace") as fh:
                for line in fh:
                    fields = line.rstrip("\n").split(None, 5)
                    if len(fields) == 6 and fields[5].startswith("/") and kind_of(fields[5].removesuffix(" (deleted)")):
                        paths.add(fields[5])
        except OSError:
            continue
    found = []
    for path in sorted(paths):
        if path.endswith(" (deleted)"):
            found.append({"kind": kind_of(path.removesuffix(" (deleted)")), "path": path,
                          "error": "the file was replaced while the server was running"})
        else:
            found.append(describe(path))
    return {"loaded": found}


# ----------------------------------------------------------------------------- the current build

def _newest(paths, suffixes):
    newest = 0.0
    for path in paths:
        if os.path.isfile(path):
            newest = max(newest, os.path.getmtime(path))
        for base, dirs, names in os.walk(path):
            dirs[:] = [d for d in dirs if d not in ("target", "node_modules", ".venv", "__pycache__")]
            for name in names:
                if name.endswith(suffixes):
                    newest = max(newest, os.path.getmtime(os.path.join(base, name)))
    return newest


# Text of the checks rustc compiles into a build with debug assertions, and into no release build.
DEBUG_MARK = b"unsafe precondition(s) violated"


def debug_problem(content, command):
    """The problem to report when a compiled module is a debug build: several times slower, not to ship."""
    return [f"the module is a debug build: run `{command}`"] if DEBUG_MARK in content else []


def current_build(bindings_dir):
    """What `bindings/node` and the newest wheel in `bindings/target/wheels` hold now, and whether
    either is older than the sources it is built from. Keys `node` and `python`; each is
    {"nativeSha256", "packageSha256", "from", "problems": [...]} or {"missing": reason}."""
    out = {}
    repo = os.path.dirname(bindings_dir)
    rust = [os.path.join(bindings_dir, "core"), os.path.join(bindings_dir, "Cargo.lock"),
            os.path.join(bindings_dir, "Cargo.toml"), os.path.join(repo, "crates")]

    node_dir = os.path.join(bindings_dir, "node")
    addons = sorted(n for n in os.listdir(node_dir) if NODE_ADDON.match(n)) if os.path.isdir(node_dir) else []
    if addons:
        path = os.path.join(node_dir, addons[0])
        entry = {**describe(path), "from": path, "problems": []}
        entry.pop("path", None)
        sources = _newest([*rust, os.path.join(node_dir, "src"), os.path.join(node_dir, "Cargo.toml"),
                           os.path.join(node_dir, "build.rs")], (".rs", ".toml", ".lock"))
        if sources > os.path.getmtime(path):
            entry["problems"].append("the addon is older than its Rust sources: run `npm run build` in bindings/node")
        with open(path, "rb") as addon:
            entry["problems"] += debug_problem(addon.read(), "npm run build")
        out["node"] = entry
    else:
        out["node"] = {"missing": "bindings/node has no built addon (npm run build)"}

    wheels_dir = os.path.join(bindings_dir, "target", "wheels")
    wheels = [os.path.join(wheels_dir, n) for n in os.listdir(wheels_dir) if n.endswith(".whl")] \
        if os.path.isdir(wheels_dir) else []
    if wheels:
        wheel = max(wheels, key=os.path.getmtime)
        entry = {"kind": "python", "from": wheel, "wheelSha256": file_sha256(wheel), "problems": []}
        with zipfile.ZipFile(wheel) as archive:
            members = [n for n in archive.namelist() if n.startswith("tower_mcp/") and not n.endswith("/")]
            native = [n for n in members if PYTHON_NATIVE.match(n.split("/")[-1]) and n.count("/") == 1]
            if native:
                content = archive.read(native[0])
                entry["nativeSha256"] = _sha([content])
                entry["problems"] += debug_problem(content, "maturin build --release")
            files = [(n[len("tower_mcp/"):], (lambda n=n: archive.read(n))) for n in members
                     if _python_member(n[len("tower_mcp/"):])]
            entry["packageSha256"], entry["packageFiles"] = _tree_sha(files), len(files)
        python_dir = os.path.join(bindings_dir, "python")
        source = os.path.join(python_dir, "python", "tower_mcp")
        if os.path.isdir(source) and python_package_sha256(source)[0] != entry["packageSha256"]:
            entry["problems"].append("the wheel does not hold the Python sources as they are now: "
                                     "run `maturin build --release` in bindings/python")
        sources = _newest([*rust, os.path.join(python_dir, "src"), os.path.join(python_dir, "Cargo.toml"),
                           os.path.join(python_dir, "pyproject.toml")], (".rs", ".toml", ".lock"))
        if sources > os.path.getmtime(wheel):
            entry["problems"].append("the wheel is older than its Rust sources: "
                                     "run `maturin build --release` in bindings/python")
        out["python"] = entry
    else:
        out["python"] = {"missing": "bindings/target/wheels has no wheel (maturin build --release)"}
    return out


def judge(found, expected_kind, current):
    """Problems with what a port loaded (`result["binding"]`), given the current build of its kind.
    Returns (summary, problems); summary is {"nativeSha256", "packageSha256", "path"} or None."""
    if not isinstance(found, dict):
        return None, ["the result does not say which binding the port loaded: run check-port again"]
    if "unavailable" in found:
        return None, [f"binding not identified ({found['unavailable']})"]
    mine = [m for m in found.get("loaded") or [] if m.get("kind") == expected_kind]
    if not mine:
        return None, [f"the port did not load the tower-mcp {expected_kind} binding at all"]
    problems = [f"{m['path']}: {m['error']}" for m in mine if m.get("error")]
    builds = sorted({(m.get("nativeSha256"), m.get("packageSha256")) for m in mine})
    if len(builds) > 1:
        problems.append(f"the port loaded {len(builds)} different builds of the binding: "
                        + ", ".join(sorted(m["path"] for m in mine)))
    first = mine[0]
    summary = {"nativeSha256": first.get("nativeSha256"), "packageSha256": first.get("packageSha256"),
               "path": first["path"]}
    now = (current or {}).get(expected_kind) or {}
    if "missing" in now:
        problems.append(f"no current build to compare with: {now['missing']}")
    elif now:
        for key, what in (("nativeSha256", "native module"), ("packageSha256", "package files")):
            if summary[key] and now.get(key) and summary[key] != now[key]:
                problems.append(f"STALE BINDING: the port ran on {what} {summary[key][:12]} ({first['path']}); "
                                f"the current build is {now[key][:12]}")
    return summary, problems
