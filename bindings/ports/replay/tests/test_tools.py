"""loc, report, and record -> replay end to end against the standard-library fake server."""

import io
import json
import os
import sys
import tempfile
import unittest
from unittest import mock

from replay import cli, report
from replay.checkport import check_port
from replay.compare import RulesError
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
            {"name": "pid", "path": "$.result.content[0].text.$json.pid", "tools": ["info"], "reason": REASON}]})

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
                      self.fixture, rules)

    def failed(self, result):
        return [r["label"] for r in result["requests"] if r["verdict"] == "fail"]

    def test_recording_covers_everything(self):
        self.assertEqual(self.info["failures"], [])
        with open(self.session, encoding="utf-8") as fh:
            lines = [json.loads(line) for line in fh]
        self.assertEqual(lines[0]["type"], "header")
        self.assertEqual(lines[-1]["type"], "footer")
        self.assertTrue(lines[0]["recordedTwice"])
        unstable = {l["label"]: [e["path"] for e in l["unstable"]] for l in lines if l.get("unstable")}
        self.assertTrue(all(label.startswith("tools/call:info:") for label in unstable), unstable)
        self.assertIn("tools/call:info:valid:1", unstable)
        self.assertEqual(unstable["tools/call:info:valid:0"],
                         ["$.result.content[0].text.$json.at", "$.result.content[0].text.$json.pid"])
        self.assertEqual(lines[-1]["unstableRequests"], len(unstable))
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
        self.assertEqual(result["summary"]["verdict"], "pass")
        self.assertEqual(set(result["summary"]["normalisers"]), {"fixture-path", "unstable-in-original"})
        self.assertEqual(result["summary"]["waivers"], [])

    def test_rule_covered_by_the_evidence_is_not_a_waiver(self):
        result = self.run_replay("", self.volatile)
        self.assertEqual((result["summary"]["verdict"], result["summary"]["waivers"]), ("pass", []))
        self.assertEqual(result["summary"]["requests"], self.info["exchanges"])

    def test_recorded_once_nothing_is_unstable(self):
        session = os.path.join(self.dir, "once.session.jsonl")
        info = record(self.original, session, self.fixture, log=lambda text: None, twice=False)
        self.assertEqual((info["recordedTwice"], info["unstable"]), (False, 0))
        result = replay(self.entry("once"), session, os.path.join(self.dir, "once.result.json"), self.fixture)
        self.assertEqual({l.split(":")[1] for l in self.failed(result)}, {"info"})
        result = replay(self.entry("once"), session, os.path.join(self.dir, "once.result.json"), self.fixture,
                        write(os.path.join(self.dir, "once.rules.json"), {"volatile": [
                            {"name": "pid", "path": "$.result.content[0].text.$json.pid", "reason": REASON},
                            {"name": "at", "path": "$.result.content[0].text.$json.at", "reason": REASON}]}))
        self.assertEqual(result["summary"]["verdict"], "pass-with-waivers")
        self.assertEqual([w["rule"] for w in result["summary"]["waivers"]], ["volatile:pid", "volatile:at"])

    def test_unstable_request_still_compares_its_stable_parts(self):
        result = self.run_replay("text")
        self.assertIn("tools/call:info:valid:0", self.failed(result))
        info = next(r for r in result["requests"] if r["label"] == "tools/call:info:valid:0")
        self.assertEqual(len(info["diffs"]), 1)
        self.assertIn('"unit": "s"', info["diffs"][0]["port"])

    def test_completions_and_subscriptions_are_exercised(self):
        session = os.path.join(self.dir, "full.session.jsonl")
        record(self.entry("full", "full"), session, self.fixture, log=lambda text: None)
        with open(session, encoding="utf-8") as fh:
            labels = [json.loads(line).get("label") for line in fh]
        for expected in ("resources/subscribe:mem://a", "resources/unsubscribe:mem://a",
                         "completion/complete:resource:mem://{key}:key", "completion/complete:prompt:ask:topic"):
            self.assertIn(expected, labels)
        ok = replay(self.entry("full2", "full"), session, os.path.join(self.dir, "full.result.json"), self.fixture)
        self.assertEqual(ok["summary"]["verdict"], "pass")
        stale = replay(self.entry("stale", "full,stale"), session, os.path.join(self.dir, "stale.result.json"), self.fixture)
        self.assertEqual(set(self.failed(stale)), {"completion/complete:resource:mem://{key}:key",
                                                   "completion/complete:prompt:ask:topic"})

    def test_missing_tool_fails_its_invalid_calls_too(self):
        result = self.run_replay("notool")
        failed = set(self.failed(result))
        self.assertIn("tools/call:info:valid:0", failed)
        invalid = [l for l in failed if l.startswith("tools/call:info:invalid")]
        recorded = [r["label"] for r in result["requests"] if r["label"].startswith("tools/call:info:invalid")]
        self.assertEqual(sorted(invalid), sorted(recorded))

    def test_same_server_over_http_passes(self):
        result = self.run_replay(http=True)
        self.assertTrue(result["summary"]["pass"], [(r["label"], r["diffs"]) for r in result["requests"] if r["diffs"]])

    def test_cosmetic_variant_passes_and_reports_every_excuse(self):
        result = self.run_replay("cosmetic")
        self.assertTrue(result["summary"]["pass"], [(r["label"], r["diffs"]) for r in result["requests"] if r["diffs"]])
        fired = result["summary"]["normalisers"]
        for name in ("server-info", "schema-cosmetic", "opaque-cursor", "absent-capability", "validation-error-text",
                     "fixture-path", "unstable-in-original"):
            self.assertIn(name, fired)
        self.assertEqual(fired["absent-capability"], 2)
        self.assertLess(result["summary"]["exact"], result["summary"]["requests"])

    def test_json_text_spelled_differently_fails_unless_a_rule_enables_it(self):
        result = self.run_replay("jsonstyle")
        self.assertEqual(result["summary"]["verdict"], "fail")
        failed = self.failed(result)
        self.assertTrue(failed and all(label.startswith("tools/call:info:") for label in failed), failed)
        rules = write(os.path.join(self.dir, "spelling-rules.json"), {
            "enable": [{"normaliser": "text-json-whitespace", "reason": REASON}]})
        result = self.run_replay("jsonstyle", rules)
        self.assertEqual(result["summary"]["verdict"], "pass-with-waivers")
        self.assertEqual(result["summary"]["waivers"][0]["rule"], "text-json-whitespace")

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
            "skip": [{"labels": "^tools/call:info:valid:", "reason": REASON}]})
        result = self.run_replay("", rules)
        self.assertEqual(result["summary"]["verdict"], "pass-with-waivers")
        self.assertGreaterEqual(result["summary"]["skipped"], 1)
        self.assertEqual(result["summary"]["waivers"][0]["rule"], "skip")
        self.assertEqual(result["summary"]["passed"] + result["summary"]["skipped"], result["summary"]["requests"])

    def test_skip_is_refused_for_a_stable_request(self):
        for labels in ("^tools/call:add:valid:0$", "^tools/call:(info|add):", "^matches-nothing$"):
            rules = write(os.path.join(self.dir, "bad-skip.json"), {"skip": [{"labels": labels, "reason": REASON}]})
            with self.assertRaises(RulesError, msg=labels):
                self.run_replay("", rules)

    def test_dead_port_fails_every_request(self):
        entry = write(os.path.join(self.dir, "dead.json"), {"command": sys.executable, "args": ["-c", "raise SystemExit(3)"]})
        result = replay(entry, self.session, os.path.join(self.dir, "dead.result.json"), self.fixture)
        self.assertEqual(result["summary"]["failed"], result["summary"]["requests"])

    def test_cli_exit_codes(self):
        out = os.path.join(self.dir, "cli.result.json")
        base = ["replay", "--session", self.session, "--out", out, "--fixture", self.fixture, "--quiet"]
        self.assertEqual(cli.main(base + ["--server-json", self.entry("cli-ok")]), 0)
        self.assertEqual(cli.main(base + ["--server-json", self.entry("cli-bad", "text")]), 1)
        skip = write(os.path.join(self.dir, "cli-skip.json"), {"skip": [{"labels": "^ping:first$", "reason": REASON}]})
        self.assertEqual(cli.main(base + ["--server-json", self.entry("cli-ok"), "--rules", skip]), 2)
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


class CheckPortTest(unittest.TestCase):
    def make(self, root, variant="", rules=None):
        port = os.path.join(root, "python", "fake")
        write(os.path.join(port, "upstream", "server.py"), "import original\n\nx = 1\n")
        write(os.path.join(port, "server.py"), "import port\nx = 1\ny = 2\n")
        write(os.path.join(port, "fixture", "data.txt"), "hello\n")
        write(os.path.join(port, "original.json"), {"command": sys.executable, "args": [FAKE], "source": "upstream"})
        write(os.path.join(port, "port.json"), {"command": sys.executable, "args": [FAKE], "source": "server.py",
                                                "env": {"FAKE_VARIANT": variant}})
        write(os.path.join(port, "cases.json"), {"add": [{"args": {"a": 1, "b": 2}, "note": "three"}]})
        write(os.path.join(port, "rules.json"), rules or {})
        write(os.path.join(port, "PORT.md"), "# fake\n\nLines changed: +0 -0 (stale)\n\nNotes.\n")
        return port

    def test_one_command_then_status(self):
        with tempfile.TemporaryDirectory() as root:
            port = self.make(root)
            messages = []
            result = check_port(port, log=messages.append)
            self.assertEqual(result["summary"]["verdict"], "pass")
            self.assertTrue(messages[0].startswith("recording the original twice (no session.jsonl yet)"))
            self.assertEqual((result["loc"]["added"], result["loc"]["removed"]), (2, 1))
            with open(os.path.join(port, "result.json"), encoding="utf-8") as fh:
                self.assertEqual(json.load(fh)["loc"]["added"], 2)
            with open(os.path.join(port, "PORT.md"), encoding="utf-8") as fh:
                self.assertIn("Lines changed: +2 -1 (total 3;", fh.read())

            messages.clear()
            check_port(port, log=messages.append)
            self.assertEqual(messages[0], "session.jsonl is current; not recording again")
            write(os.path.join(port, "cases.json"), {"add": [{"args": {"a": 5, "b": 5}, "note": "ten"}]})
            messages.clear()
            check_port(port, log=messages.append)
            self.assertIn("cases.json changed", messages[0])
            write(os.path.join(port, "original.json"), {"command": sys.executable, "args": [FAKE], "source": "upstream",
                                                        "env": {"X": "1"}})
            messages.clear()
            check_port(port, log=messages.append)
            self.assertIn("original.json changed", messages[0])

            self.assertEqual(report.main(["--root", root]), 0)
            with open(os.path.join(root, "STATUS.json"), encoding="utf-8") as fh:
                status = json.load(fh)
            self.assertTrue(status["verified"])
            row = status["ports"][0]
            self.assertEqual((row["verdict"], row["problems"], row["linesChanged"]),
                             ("pass", [], {"added": 2, "removed": 1}))
            self.assertEqual(status["totals"]["pass"], 1)

    def test_status_does_not_trust_a_stale_result(self):
        with tempfile.TemporaryDirectory() as root:
            port = self.make(root)
            check_port(port, log=lambda text: None)
            entry = {"command": sys.executable, "args": [FAKE], "source": "server.py", "env": {"FAKE_VARIANT": "text"}}
            write(os.path.join(port, "port.json"), entry)  # the port regresses after result.json was written
            report.main(["--root", root])
            with open(os.path.join(root, "STATUS.json"), encoding="utf-8") as fh:
                row = json.load(fh)["ports"][0]
            self.assertEqual(row["verdict"], "fail")
            self.assertIn("result.json disagrees with a fresh replay; fresh verdict used", row["problems"])

    def bindings(self, root):
        """A stand-in for bindings/: a node package with an addon, as report.py reads the current build."""
        node = os.path.join(root, "bindings", "node")
        write(os.path.join(node, "package.json"), {"name": "fake", "files": ["index.js"]})
        write(os.path.join(node, "index.js"), "// current\n")
        with open(os.path.join(node, "tower-mcp.linux-x64-gnu.node"), "wb") as fh:
            fh.write(b"current addon" * 400)
        return os.path.dirname(node)

    def bound(self, root, package):
        """A port in the npm ecosystem whose server maps the addon in `package` (None: no addon)."""
        port = os.path.join(root, "npm", "fake")
        os.makedirs(os.path.dirname(port), exist_ok=True)
        if not os.path.isdir(port):
            os.rename(self.make(root), port)
        env = {"FAKE_VARIANT": "binding", "FAKE_BINDING": os.path.join(package, "tower-mcp.linux-x64-gnu.node")} \
            if package else {}
        write(os.path.join(port, "port.json"), {"command": sys.executable, "args": [FAKE], "source": "server.py",
                                                "env": env})
        return port

    def status(self, root, bindings, *extra):
        with mock.patch("sys.stderr", io.StringIO()) as err, mock.patch("sys.stdout", io.StringIO()):
            code = report.main(["--root", root, "--bindings", bindings, *extra])
        with open(os.path.join(root, "STATUS.json"), encoding="utf-8") as fh:
            return code, json.load(fh), err.getvalue()

    @unittest.skipUnless(os.path.exists("/proc/self/maps"), "needs /proc")
    def test_the_build_a_port_loaded_is_recorded_and_checked(self):
        import shutil
        with tempfile.TemporaryDirectory() as root, tempfile.TemporaryDirectory() as outside:
            bindings = self.bindings(outside)
            node = os.path.join(bindings, "node")
            # A port that loads the package from the build directory itself.
            port = self.bound(root, node)
            result = check_port(port, log=lambda text: None)
            (module,) = result["binding"]["loaded"]
            self.assertEqual((module["kind"], module["path"], module["packageFiles"]),
                             ("node", os.path.join(node, "tower-mcp.linux-x64-gnu.node"), 2))
            code, status, _ = self.status(root, bindings)
            row = status["ports"][0]
            self.assertEqual((code, row["verdict"], row["problems"]), (0, "pass", []))
            self.assertEqual(row["binding"]["nativeSha256"], status["binding"]["node"]["current"]["nativeSha256"])
            self.assertTrue(status["binding"]["node"]["ok"])

            # A port that loads a copy: fine while the copy is the build ...
            copy = os.path.join(outside, "tree", "node_modules", "fake")
            shutil.copytree(node, copy)
            self.bound(root, copy)
            code, status, _ = self.status(root, bindings)
            self.assertEqual((code, status["ports"][0]["verdict"]), (0, "pass"))
            # ... and a failure once the JavaScript next to the addon is no longer what would be published,
            write(os.path.join(node, "index.js"), "// changed after the copy was made\n")
            code, status, err = self.status(root, bindings)
            row = status["ports"][0]
            self.assertEqual((code, row["verdict"], row["replayVerdict"]), (1, "fail", "pass"))
            self.assertTrue(any(p.startswith("STALE BINDING: the port ran on package files") for p in row["problems"]))
            self.assertIn("1 port(s) did not run on the current build: fake", err)
            self.assertEqual(status["totals"]["pass"], 0)
            # ... or the addon was built again. The result file written by check-port is evidence enough.
            shutil.copy(os.path.join(node, "index.js"), copy)
            check_port(port, log=lambda text: None)
            with open(os.path.join(node, "tower-mcp.linux-x64-gnu.node"), "wb") as fh:
                fh.write(b"rebuilt addon" * 400)
            code, status, _ = self.status(root, bindings, "--trust-results")
            row = status["ports"][0]
            self.assertEqual((code, row["verdict"]), (1, "fail"))
            self.assertTrue(any(p.startswith("STALE BINDING: the port ran on native module") for p in row["problems"]))
            with open(os.path.join(root, "STATUS.md"), encoding="utf-8") as fh:
                self.assertIn("## Binding", fh.read())

            # A port that never loads the binding is not a port.
            self.bound(root, None)
            code, status, _ = self.status(root, bindings)
            row = status["ports"][0]
            self.assertEqual((code, row["verdict"]), (1, "fail"))
            self.assertIn("the port did not load the tower-mcp node binding at all", row["problems"])

    def test_prepare_runs_before_every_start(self):
        with tempfile.TemporaryDirectory() as root:
            port = self.make(root)
            log = os.path.join(root, "prepared.log")
            entry = {"command": sys.executable, "args": [FAKE], "source": "server.py",
                     "prepare": [sys.executable, "-c",
                                 "import sys; open(sys.argv[1], 'a').write('x')", log]}
            write(os.path.join(port, "port.json"), entry)
            check_port(port, log=lambda text: None)
            check_port(port, log=lambda text: None)
            with open(log, encoding="utf-8") as fh:
                self.assertEqual(fh.read(), "xx")   # once per start of the port; the original has no such step
            write(os.path.join(port, "port.json"), {**entry, "prepare": [sys.executable, "-c", "raise SystemExit(3)"]})
            with self.assertRaisesRegex(HarnessError, '"prepare" failed with exit code 3'):
                check_port(port, log=lambda text: None)
            write(os.path.join(port, "port.json"), {**entry, "prepare": "sh sync.sh"})
            with self.assertRaisesRegex(HarnessError, '"prepare" must be a command as a list of strings'):
                check_port(port, log=lambda text: None)

    def test_cli(self):
        with tempfile.TemporaryDirectory() as root:
            self.assertEqual(cli.main(["check-port", self.make(root)]), 0)
            self.assertEqual(cli.main(["check-port", self.make(root, "desc")]), 1)
            waiver = {"ignore": [{"path": "$.result.tools[*].description", "reason": REASON}]}
            self.assertEqual(cli.main(["check-port", self.make(root, "desc", waiver)]), 0)
            with open(os.path.join(root, "python", "fake", "result.json"), encoding="utf-8") as fh:
                self.assertEqual(json.load(fh)["summary"]["verdict"], "pass-with-waivers")
            self.assertEqual(cli.main(["check-port", os.path.join(root, "nope")]), 2)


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
            summary = {"pass": True, "verdict": "pass", "requests": 30, "passed": 30, "failed": 0, "skipped": 0,
                       "exact": 20, "normalisers": {"schema-cosmetic": 1, "validation-error-text": 9}, "waivers": []}
            write(os.path.join(good, "result.json"), {"recordedTwice": True, "summary": summary})
            waived = os.path.join(root, "python", "waived")
            write(os.path.join(waived, "result.json"), {
                "recordedTwice": True, "loc": {"added": 7, "removed": 1},
                "summary": dict(summary, verdict="pass-with-waivers", waivers=[
                    {"rule": "ignore:$.result._meta", "reason": "client never reads it", "requests": ["a", "b"]}])})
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
            self.assertEqual(report.main(["--root", root, "--trust-results"]), 0)
            with open(os.path.join(root, "STATUS.json"), encoding="utf-8") as fh:
                status = json.load(fh)
            totals = status["totals"]
            self.assertEqual(totals["ports"], 4)
            self.assertEqual((totals["pass"], totals["pass-with-waivers"], totals["fail"], totals["missing"]), (1, 1, 1, 1))
            self.assertFalse(status["verified"])
            rows = {r["id"]: r for r in status["ports"]}
            self.assertEqual(rows["good"]["linesChanged"], {"added": 3, "removed": 2})
            self.assertEqual(rows["good"]["rules"], {"volatile": 1})
            self.assertEqual(rows["good"]["problems"], [])
            self.assertEqual(rows["bad"]["verdict"], "fail")
            self.assertEqual(rows["waived"]["verdict"], "pass-with-waivers")
            self.assertEqual(rows["waived"]["linesChanged"], {"added": 7, "removed": 1})
            self.assertIn("session was recorded once; record twice so unstable answers are marked", rows["bad"]["problems"])
            self.assertIn("PORT.md missing", rows["bad"]["problems"])
            self.assertIn("session has no valid call of tool 't'", rows["bad"]["problems"])
            self.assertEqual(rows["good"]["tools"], 1)
            self.assertEqual(rows["empty"]["verdict"], "missing")
            with open(os.path.join(root, "STATUS.md"), encoding="utf-8") as fh:
                text = fh.read()
            self.assertIn("**1 of 4 ports pass their recorded replay with no waiver.** 1 more pass only with", text)
            self.assertIn("- `ignore:$.result._meta` on 2 request(s) (a, b): client never reads it", text)
            self.assertIn("(NOT re-run)", text)
            self.assertIn("| python | good | PASS | 30 / 30 | 20 (67%) | schema-cosmetic x1, validation-error-text x9 | "
                          "volatile 1 | 1 | 0 | +3 -2 |", text)
            self.assertIn("**A pass is not identical bytes.** Of 70 requests, 68 matched; 48 (69%) were answered "
                          "byte-for-byte as recorded, and 20 matched only after a named normaliser", text)
            self.assertIn("| python | 2 | 1 | 1 | 0 | 60 | 60 | 40 (67%) | 20 |", text)
            self.assertIn("| `validation-error-text` | 0 | 18 | 18 |", text)
            self.assertEqual(totals["answers"]["byteForByte"], 48)
            self.assertEqual(rows["good"]["normalised"], 10)

    def test_hand_written_sections_are_kept(self):
        with tempfile.TemporaryDirectory() as root:
            os.makedirs(os.path.join(root, "python", "empty"))
            write(os.path.join(root, "STATUS.md"), "# old\n\nold table\n\n" + report.MARKER + "\n\n## Notes\n\nkept\n")
            for _ in range(2):
                self.assertEqual(report.main(["--root", root, "--trust-results"]), 0)
                with open(os.path.join(root, "STATUS.md"), encoding="utf-8") as fh:
                    text = fh.read()
                self.assertNotIn("old table", text)
                self.assertEqual(text.count(report.MARKER), 1)
                self.assertTrue(text.endswith(report.MARKER + "\n\n## Notes\n\nkept\n"))
                self.assertIn("# Port replay status", text.split(report.MARKER)[0])


if __name__ == "__main__":
    unittest.main()
