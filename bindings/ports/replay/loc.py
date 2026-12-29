"""Lines changed between an original server and its port, from a real diff."""

import difflib
import os
import shutil
import subprocess
import tempfile

_SKIP_DIRS = {".git", "node_modules", "__pycache__", ".venv", "venv", "dist", "build", ".mypy_cache",
              ".pytest_cache", "target"}


def _files(root):
    if os.path.isfile(root):
        return {os.path.basename(root): root}
    found = {}
    for base, dirs, names in os.walk(root):
        dirs[:] = sorted(d for d in dirs if d not in _SKIP_DIRS)
        for name in sorted(names):
            path = os.path.join(base, name)
            found[os.path.relpath(path, root)] = path
    return found


def _lines(path):
    """Non-blank lines (blank-line-only changes never count), or None for a binary file."""
    if path is None:
        return []
    with open(path, "rb") as fh:
        data = fh.read()
    if b"\0" in data:
        return None
    return [line for line in data.decode("utf-8", "replace").splitlines() if line.strip()]


def _diff_counts(lines_old, lines_new):
    """(added, removed) between two lists of non-blank lines, from diff(1); difflib when it is unavailable."""
    if shutil.which("diff"):
        with tempfile.TemporaryDirectory(prefix="replay-loc-") as tmp:
            paths = []
            for name, lines in (("original", lines_old), ("port", lines_new)):
                paths.append(os.path.join(tmp, name))
                with open(paths[-1], "w", encoding="utf-8") as fh:
                    fh.write("".join(line + "\n" for line in lines))
            proc = subprocess.run(["diff", "-U0", "--", *paths], capture_output=True)
        if proc.returncode in (0, 1):
            added = removed = 0
            for line in proc.stdout.splitlines():
                if line.startswith(b"+") and not line.startswith(b"+++"):
                    added += 1
                elif line.startswith(b"-") and not line.startswith(b"---"):
                    removed += 1
            return added, removed
    added = removed = 0
    for line in difflib.unified_diff(lines_old, lines_new, lineterm="", n=0):
        if line.startswith("+") and not line.startswith("+++"):
            added += 1
        elif line.startswith("-") and not line.startswith("---"):
            removed += 1
    return added, removed


def loc(original, port):
    """Compare two files, or two directories file by file (matched by relative path)."""
    for path in (original, port):
        if not os.path.exists(path):
            raise FileNotFoundError(path)
    files_a, files_b = _files(original), _files(port)
    if os.path.isfile(original) and os.path.isfile(port):
        pairs = {os.path.basename(port): (original, port)}
    else:
        pairs = {rel: (files_a.get(rel), files_b.get(rel)) for rel in sorted(set(files_a) | set(files_b))}
    report = {"added": 0, "removed": 0, "originalLines": 0, "portLines": 0, "files": []}
    for rel, (old, new) in pairs.items():
        lines_old, lines_new = _lines(old), _lines(new)
        if lines_old is None or lines_new is None:
            continue  # binary
        added, removed = _diff_counts(lines_old, lines_new)
        report["added"] += added
        report["removed"] += removed
        report["originalLines"] += len(lines_old)
        report["portLines"] += len(lines_new)
        if added or removed:
            report["files"].append({"file": rel, "added": added, "removed": removed,
                                    "status": "added" if old is None else "removed" if new is None else "changed"})
    report["total"] = report["added"] + report["removed"]
    return report


def format_loc(report):
    lines = [f"Lines changed: +{report['added']} -{report['removed']} "
             f"(total {report['total']}; original {report['originalLines']} lines, port {report['portLines']} lines)"]
    for item in report["files"]:
        lines.append(f"  {item['file']}: +{item['added']} -{item['removed']} ({item['status']})")
    return "\n".join(lines)
