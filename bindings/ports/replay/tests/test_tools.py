"""loc, report, and record -> replay end to end against the standard-library fake server."""

import json
import os
import sys
import tempfile
import unittest

from replay import cli, report
from replay.loc import loc
from replay.session import HarnessError, load_cases, record, replay

HERE = os.path.dirname(os.path.abspath(__file__))
FAKE = os.path.join(HERE, "fake_server.py")
HTTP_PORT = 8410
REASON = "written reason for the test"


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as fh:
        fh.write(text if isinstance(text, str) else json.dumps(text))
    return path


class LocTest(unittest.TestCase):
    def test_file_pair_ignores_blank_lines(self):
        with tempfile.TemporaryDirectory() as tmp:
            a = write(os.path.join(tmp, "a.py"), "import fastmcp\n\nx = 1\ny = 2\n\n\nz = 3\n")
            b = write(os.path.join(tmp, "b.py"), "import tower_mcp\nx = 1\n\ny = 2\nz = 3\nw = 4\n\n")
            got = loc(a, b)
            self.assertEqual((got["added"], got["removed"], got["total"]), (2, 1, 3))
            self.assertEqual((got["originalLines"], got["portLines"]), (4, 5))
            self.assertEqual(loc(a, a)["total"], 0)

    def test_directories(self):
        with tempfile.TemporaryDirectory() as tmp:
            write(os.path.join(tmp, "o", "server.py"), "a\nb\n")
            write(os.path.join(tmp, "o", "gone.py"), "x\ny\n")
            write(os.path.join(tmp, "o", "node_modules", "dep.js"), "ignored\n")
            write(os.path.join(tmp, "p", "server.py"), "a\nc\n")
            write(os.path.join(tmp, "p", "new.py"), "n\n")
            got = loc(os.path.join(tmp, "o"), os.path.join(tmp, "p"))
            self.assertEqual((got["added"], got["removed"]), (2, 3))
            self.assertEqual({f["file"]: f["status"] for f in got["files"]},
                             {"server.py": "changed", "gone.py": "removed", "new.py": "added"})

    def test_cli(self):
        with tempfile.TemporaryDirectory() as tmp:
            a = write(os.path.join(tmp, "a.py"), "x\n")
            self.assertEqual(cli.main(["loc", "--original", a, "--port", a]), 0)
            self.assertEqual(cli.main(["loc", "--original", a, "--port", os.path.join(tmp, "none")]), 2)


class EndToEndTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory()
        cls.dir = cls.tmp.name
        cls.fixture = os.path.join(cls.dir, "fx")
        write(os.path.join(cls.fixture, "data.txt"), "hello\n")
        cls.original = cls.entry("original")
        cls.session = os.path.join(cls.dir, "session.jsonl")
        cls.info = record(cls.original, cls.session, cls.fixture, log=lambda text: None)
        cls.volatile = write(os.path.join(cls.dir, "rules.json"), {"volatile": [
            {"name": "pid", "path": "$.result.content[0].text.$json.pid", "tools": ["info"], "reason": REASON},
            {"name": "time", "path": "$.result.content[0].text.$json.at", "tools": ["info"], "reason": REASON}]})

    @classmethod
    def tearDownClass(cls):
        cls.tmp.cleanup()

    @classmethod
    def entry(cls, name, variant="", http=False):
        entry = {"command": sys.executable, "args": [FAKE], "env": {"FAKE_VARIANT": variant}}
        if http:
            entry["args"] += ["--http", str(HTTP_PORT)]
            entry["url"] = f"http://127.0.0.1:{HTTP_PORT}/mcp"
        return write(os.path.join(cls.dir, f"{name}.json"), entry)

    def run_replay(self, variant="", rules=None, http=False):
        name = (variant or "same").replace(",", "-") + ("-http" if http else "")
        return replay(self.entry(name, variant, http), self.session, os.path.join(self.dir, f"{name}.result.json"),
                      self.fixture, rules or self.volatile)

    def failed(self, result):
        return [r["label"] for r in result["requests"] if r["verdict"] == "fail"]

    def test_recording_covers_everything(self):
        self.assertEqual(self.info["failures"], [])
        with open(self.session, encoding="utf-8") as fh:
            lines = [json.loads(line) for line in fh]
        self.assertEqual(lines[0]["type"], "header")
        self.assertEqual(lines[-1]["type"], "footer")
        labels = [l["label"] for l in lines if l["type"] == "exchange"]
        self.assertEqual(len(labels), len(set(labels)))
        for expected in ("initialize:2025-11-25", "ping:first", "tools/list", "tools/list:page2", "resources/list",
                         "resources/templates/list", "prompts/list", "tools/call:unknown-tool",
                         "resources/read:unknown-resource", "prompts/get:unknown-prompt", "ping:last"):
            self.assertIn(expected, labels)
        for tool in ("add", "info", "fail", "count"):  # the last two are only on page two
            mine = [l for l in labels if l.startswith(f"tools/call:{tool}:")]
            self.assertGreaterEqual(len([l for l in mine if ":valid:" in l]), 1, tool)
            self.assertGreaterEqual(len([l for l in mine if ":invalid-" in l]), 2, tool)
        self.assertEqual([l for l in lines if l["type"] == "notify"][0]["request"]["method"], "notifications/initialized")
        count = next(l for l in lines if l.get("label") == "tools/call:count:valid:0")
        self.assertEqual(count["request"]["params"]["arguments"], {"n": 2})
        self.assertEqual([e["params"]["progress"] for e in count["events"]], [1, 2])
        info = next(l for l in lines if l.get("label") == "tools/call:info:valid:0")
        text = json.loads(info["response"]["result"]["content"][0]["text"])
        self.assertEqual((text["fixture"], text["files"]), ("${FIXTURE}", ["data.txt"]))
        self.assertTrue(os.path.exists(self.session + ".stderr.log"))

    def test_same_server_passes(self):
        result = self.run_replay()
        self.assertTrue(result["summary"]["pass"], self.failed(result))
        fired = set(result["summary"]["normalisers"])
        self.assertTrue({"fixture-path", "volatile:pid"} <= fired <= {"fixture-path", "volatile:pid", "volatile:time"}, fired)
        self.assertEqual(result["summary"]["requests"], self.info["exchanges"])

    def test_without_rules_volatile_values_fail(self):
        result = replay(self.entry("norules"), self.session, os.path.join(self.dir, "norules.result.json"), self.fixture)
        self.assertEqual({l.split(":")[1] for l in self.failed(result)}, {"info"})

    def test_same_server_over_http_passes(self):
        result = self.run_replay(http=True)
        self.assertTrue(result["summary"]["pass"], [(r["label"], r["diffs"]) for r in result["requests"] if r["diffs"]])

    def test_cosmetic_variant_passes_and_reports_every_excuse(self):
        result = self.run_replay("cosmetic")
        self.assertTrue(result["summary"]["pass"], [(r["label"], r["diffs"]) for r in result["requests"] if r["diffs"]])
        fired = result["summary"]["normalisers"]
        for name in ("server-info", "schema-cosmetic", "opaque-cursor", "absent-capability", "validation-error-text",
                     "fixture-path", "volatile:pid"):
            self.assertIn(name, fired)
        self.assertEqual(fired["absent-capability"], 2)
        self.assertLess(result["summary"]["exact"], result["summary"]["requests"])

    def test_real_differences_fail(self):
        expectations = {
            "desc": {"tools/list"},
            "text": {"tools/call:add:valid:0"},
            "success": {"tools/call:fail:valid:0"},
            "wordy": {"tools/call:fail:valid:0"},
            "noprogress": {"tools/call:count:valid:0"},
            "rpcerror": {"tools/call:add:invalid-missing:0", "tools/call:fail:invalid-type:1"},
            "notool": {"tools/list", "tools/call:info:valid:0"},
        }
        for variant, labels in expectations.items():
            result = self.run_replay(variant)
            self.assertFalse(result["summary"]["pass"], variant)
            self.assertEqual(result["summary"]["verdict"], "fail")
            self.assertTrue(labels <= set(self.failed(result)), (variant, self.failed(result)))
            self.assertEqual(result["requests"][0]["verdict"], "pass", "the variant server must have run")

    def test_skip_rule_is_counted_not_hidden(self):
        rules = write(os.path.join(self.dir, "skip.json"), {
            "skip": [{"labels": "^tools/call:info:", "reason": REASON}]})
        result = self.run_replay("", rules)
        self.assertTrue(result["summary"]["pass"])
        self.assertGreaterEqual(result["summary"]["skipped"], 3)
        self.assertEqual(result["summary"]["passed"] + result["summary"]["skipped"], result["summary"]["requests"])

    def test_dead_port_fails_every_request(self):
        entry = write(os.path.join(self.dir, "dead.json"), {"command": sys.executable, "args": ["-c", "raise SystemExit(3)"]})
        result = replay(entry, self.session, os.path.join(self.dir, "dead.result.json"), self.fixture)
        self.assertEqual(result["summary"]["failed"], result["summary"]["requests"])

    def test_cli_exit_codes(self):
        out = os.path.join(self.dir, "cli.result.json")
        base = ["replay", "--session", self.session, "--out", out, "--fixture", self.fixture, "--quiet"]
        self.assertEqual(cli.main(base + ["--server-json", self.entry("cli-ok"), "--rules", self.volatile]), 0)
        self.assertEqual(cli.main(base + ["--server-json", self.entry("cli-bad", "text"), "--rules", self.volatile]), 1)
        bad_rules = write(os.path.join(self.dir, "bad-rules.json"), {"volatile": [{"name": "x", "regex": "x"}]})
        self.assertEqual(cli.main(base + ["--server-json", self.entry("cli-ok"), "--rules", bad_rules]), 2)

    def test_cases_file(self):
        cases = write(os.path.join(self.dir, "cases.json"), {
            "add": {"cases": [{"args": {"a": 20, "b": 22}, "note": "the answer"}], "auto": False},
            "$sequence": [{"tool": "count", "args": {"n": 3}, "note": "first"}]})
        session = os.path.join(self.dir, "cases.session.jsonl")
        record(self.original, session, self.fixture, cases, log=lambda text: None)
        with open(session, encoding="utf-8") as fh:
            lines = [json.loads(line) for line in fh if '"exchange"' in line]
        add = [l for l in lines if l["label"].startswith("tools/call:add:valid")]
        self.assertEqual([l["request"]["params"]["arguments"] for l in add], [{"a": 20, "b": 22}])
        self.assertEqual(add[0]["response"]["result"]["structuredContent"], {"result": 42})
        calls = [l["label"] for l in lines if l["request"]["method"] == "tools/call"]
        self.assertEqual(calls[0], "tools/call:count:sequence:0")
        missing = next(l for l in lines if l["label"] == "tools/call:add:invalid-missing:0")
        self.assertEqual(missing["request"]["params"]["arguments"], {"b": 22})

    def test_bad_cases_are_refused(self):
        for bad in ({"add": {"cases": [], "auto": False}}, {"add": [{"note": "no args"}]}, {"add": "x"}):
            path = write(os.path.join(self.dir, "bad-cases.json"), bad)
            with self.assertRaises(HarnessError):
                load_cases(path)
        path = write(os.path.join(self.dir, "unknown-cases.json"), {"nope": [{"args": {}}]})
        with self.assertRaises(HarnessError):
            record(self.original, os.path.join(self.dir, "unknown.jsonl"), self.fixture, path, log=lambda text: None)


class ReportTest(unittest.TestCase):
    def test_status_files(self):
        with tempfile.TemporaryDirectory() as root:
            good = os.path.join(root, "python", "good")
            write(os.path.join(good, "original.json"), {"command": "python", "args": ["original.py"]})
            write(os.path.join(good, "port.json"), {"command": "python", "args": ["server.py"]})
            write(os.path.join(good, "cases.json"), "{}")
            call = {"type": "exchange", "request": {"method": "tools/call", "params": {"name": "t"}}, "response": {}}
            write(os.path.join(good, "session.jsonl"), "\n".join(json.dumps(line) for line in [
                {"type": "exchange", "request": {"method": "tools/list"}, "response": {"result": {"tools": [{"name": "t"}]}}},
                {**call, "kind": "valid"}, {**call, "kind": "invalid-missing"}, {**call, "kind": "invalid-type"},
                {**call, "kind": "unknown-tool"}]))
            write(os.path.join(good, "rules.json"), {"volatile": [{"name": "t", "regex": "x", "reason": REASON}]})
            write(os.path.join(good, "result.json"), {"summary": {
                "pass": True, "verdict": "pass", "requests": 30, "passed": 30, "failed": 0, "skipped": 0, "exact": 20,
                "normalisers": {"schema-cosmetic": 1, "validation-error-text": 9}}})
            write(os.path.join(good, "PORT.md"), "# good\n\nLines changed: +3 -2 (total 5; original 80 lines, port 81 lines)\n")
            bad = os.path.join(root, "node", "bad")
            write(os.path.join(bad, "session.jsonl"), json.dumps(
                {"type": "exchange", "request": {"method": "tools/list"}, "response": {"result": {"tools": [{"name": "t"}]}}}))
            write(os.path.join(bad, "result.json"), {"summary": {
                "pass": False, "verdict": "fail", "requests": 10, "passed": 8, "failed": 2, "skipped": 0, "exact": 8,
                "normalisers": {}}})
            os.makedirs(os.path.join(root, "node", "empty"))
            os.makedirs(os.path.join(root, "replay", "samples"))
            os.makedirs(os.path.join(root, "upstream", "thing"))
            self.assertEqual(report.main(["--root", root]), 0)
            with open(os.path.join(root, "STATUS.json"), encoding="utf-8") as fh:
                status = json.load(fh)
            self.assertEqual(status["totals"]["ports"], 3)
            self.assertEqual((status["totals"]["pass"], status["totals"]["fail"], status["totals"]["missing"]), (1, 1, 1))
            rows = {r["id"]: r for r in status["ports"]}
            self.assertEqual(rows["good"]["linesChanged"], {"added": 3, "removed": 2})
            self.assertEqual(rows["good"]["rules"], {"volatile": 1})
            self.assertEqual(rows["good"]["problems"], [])
            self.assertEqual(rows["bad"]["verdict"], "fail")
            self.assertIn("PORT.md missing", rows["bad"]["problems"])
            self.assertIn("session has no valid call of tool 't'", rows["bad"]["problems"])
            self.assertEqual(rows["good"]["tools"], 1)
            self.assertEqual(rows["empty"]["verdict"], "missing")
            with open(os.path.join(root, "STATUS.md"), encoding="utf-8") as fh:
                text = fh.read()
            self.assertIn("**1 of 3 ports pass", text)
            self.assertIn("| python | good | PASS | 1 | 30 | 30 | 20 | 0 | schema-cosmetic x1, validation-error-text x9 | volatile 1 | +3 -2 |", text)


if __name__ == "__main__":
    unittest.main()
