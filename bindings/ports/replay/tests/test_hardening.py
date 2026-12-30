"""Credential guards, local synthetic URLs, excluded tools, paths as keys, timeouts, more than two runs."""

import io
import json
import os
import sys
import tempfile
import unittest
from unittest import mock

from replay import cli, report, synth
from replay.checkport import check_port
from replay.compare import apply_unstable, compare, map_strings, rewrite_dirs, sort_json_keys, unstable_entries
from replay.session import (HarnessError, find_leaks, load_cases, merge_unstable, record, recorded_server_dirs,
                            replay, scrubbed_environment, upgrade_marks, withheld_values)

HERE = os.path.dirname(os.path.abspath(__file__))
FAKE = os.path.join(HERE, "fake_server.py")
HTTP_PORT = 8411
# A made-up value planted in the environment to prove the guards catch it.
PLANTED = "planted-value-0123456789"
REASON = "it POSTs to the vendor's feedback endpoint"


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as fh:
        fh.write(text if isinstance(text, str) else json.dumps(text))
    return path


class Case(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dir = tmp.name
        self.fixture = os.path.join(self.dir, "fx")
        write(os.path.join(self.fixture, "data.txt"), "hello\n")

    def entry(self, name, variant="", env=None, timeout=None, http=False):
        entry = {"command": sys.executable, "args": [FAKE], "env": {"FAKE_VARIANT": variant, **(env or {})}}
        if timeout is not None:
            entry["timeoutSec"] = timeout
        if http:
            entry["args"] += ["--http", str(HTTP_PORT)]
            entry["url"] = f"http://127.0.0.1:{HTTP_PORT}/mcp"
        return write(os.path.join(self.dir, f"{name}.json"), entry)

    def path(self, name):
        return os.path.join(self.dir, name)

    def record(self, entry, name="session.jsonl", cases=None, **kwargs):
        return record(entry, self.path(name), self.fixture, cases, log=lambda text: None, **kwargs)

    def lines(self, name="session.jsonl"):
        with open(self.path(name), encoding="utf-8") as fh:
            return [json.loads(line) for line in fh]

    def line(self, label, name="session.jsonl"):
        return next(l for l in self.lines(name) if l.get("label") == label)

    def replay(self, entry, name="session.jsonl", rules=None):
        return replay(entry, self.path(name), self.path("result.json"), self.fixture, rules)


class CredentialTest(Case):
    def test_credentials_are_not_passed_on(self):
        env = {"REPLAY_TEST_TOKEN": PLANTED, "GH_ENTERPRISE": "x" * 20, "aws_profile": "p" * 20,
               "MY_PASSWORD": "pw", "REPLAY_TEST_PLAIN": "kept-value", "AWS_CA_BUNDLE": "/etc/ca.pem"}
        with mock.patch.dict(os.environ, env):
            passed = scrubbed_environment()
            for name in ("REPLAY_TEST_TOKEN", "GH_ENTERPRISE", "aws_profile", "MY_PASSWORD"):
                self.assertNotIn(name, passed)
            self.assertEqual(passed["REPLAY_TEST_PLAIN"], "kept-value")
            self.assertEqual(passed["AWS_CA_BUNDLE"], "/etc/ca.pem")
            self.assertIn("PATH", passed)

    def test_a_server_that_echoes_its_environment_has_nothing_to_show(self):
        cases = write(self.path("cases.json"), {"getenv": [
            {"args": {"name": "REPLAY_TEST_TOKEN"}, "note": "withheld"},
            {"args": {"name": "REPLAY_TEST_PLAIN"}, "note": "passed on"},
            {"args": {"name": "FROM_ENTRY_TOKEN"}, "note": "the entry's own env is not filtered"}]})
        entry = self.entry("getenv", "getenv", env={"FROM_ENTRY_TOKEN": "entry-token-value"})
        with mock.patch.dict(os.environ, {"REPLAY_TEST_TOKEN": PLANTED, "REPLAY_TEST_PLAIN": "kept-value"}):
            info = self.record(entry, cases=cases)
        self.assertEqual(info["failures"], [])
        seen = [json.loads(self.line(f"tools/call:getenv:valid:{i}")["response"]["result"]["content"][0]["text"])
                for i in range(3)]
        self.assertEqual(seen, [{"REPLAY_TEST_TOKEN": None}, {"REPLAY_TEST_PLAIN": "kept-value"},
                                {"FROM_ENTRY_TOKEN": "entry-token-value"}])
        with open(self.path("session.jsonl"), encoding="utf-8") as fh:
            self.assertNotIn(PLANTED, fh.read())

    def test_a_session_holding_a_credential_is_not_written(self):
        leaked = write(self.path("config.txt"), PLANTED + "\n")
        entry = self.entry("leak", "leak", env={"FAKE_LEAK_FILE": leaked})
        with mock.patch.dict(os.environ, {"REPLAY_TEST_TOKEN": PLANTED}):
            with self.assertRaises(HarnessError) as caught:
                self.record(entry)
            message = str(caught.exception)
            self.assertIn("REPLAY_TEST_TOKEN", message)
            self.assertIn("tools/call:leak:valid:0", message)
            self.assertNotIn(PLANTED, message)
            self.assertFalse(os.path.exists(self.path("session.jsonl")))
            # The command line reports it as "could not run", and still writes nothing.
            err = io.StringIO()
            with mock.patch("sys.stderr", err):
                code = cli.main(["record", "--server-json", entry, "--out", self.path("cli.jsonl"),
                                 "--fixture", self.fixture])
            self.assertEqual(code, 2)
            self.assertIn("refusing to write", err.getvalue())
            self.assertFalse(os.path.exists(self.path("cli.jsonl")))
        # Without the variable in the environment there is nothing to protect.
        self.assertEqual(self.record(entry)["failures"], [])

    def test_which_values_are_searched_for(self):
        env = {"REPLAY_TEST_TOKEN": PLANTED, "SHORT_TOKEN": "abc", "GH_HOST_PATH": "/shared/dir/name",
               "REPLAY_TEST_PLAIN": "see /shared/dir/name/file", "OTHER_SECRET": "from-the-entry-0001"}
        with mock.patch.dict(os.environ, env):
            names = [name for name, _ in withheld_values({"env": {"X": "from-the-entry-0001"}})]
            self.assertIn("REPLAY_TEST_TOKEN", names)
            self.assertNotIn("SHORT_TOKEN", names)      # shorter than 12: a flag, not a credential
            self.assertNotIn("GH_HOST_PATH", names)     # the server is handed the same text anyway
            self.assertNotIn("OTHER_SECRET", names)     # the entry passes this value itself
            self.assertIn("OTHER_SECRET", [name for name, _ in withheld_values({})])
        quoted = 'pass"word\\with-escapes'
        lines = [{"type": "exchange", "label": "a", "response": {"result": {"text": f"x {PLANTED} y"}}},
                 {"type": "exchange", "label": "b", "response": {"result": {"text": json.dumps({"k": quoted})}}},
                 {"type": "exchange", "label": "c", "response": {"result": {"text": "clean"}}}]
        self.assertEqual(find_leaks(lines, [("T", PLANTED), ("Q", quoted)]), [("T", "a"), ("Q", "b")])


class SynthTest(unittest.TestCase):
    def test_no_synthetic_value_names_a_remote_host(self):
        schema = {"type": "object", "properties": {
            "url": {"type": "string"}, "link": {"type": "string"}, "callback_url": {"type": "string"},
            "page": {"type": "string", "format": "uri"}, "ref": {"type": "string", "format": "uri-reference"},
            "site": {"type": "string", "format": "url"}, "iri": {"type": "string", "format": "iri"},
            "host": {"type": "string", "format": "hostname"}}}
        values = synth.synth(schema, everything=True)
        self.assertEqual(set(values), set(schema["properties"]))
        for name, value in values.items():
            if name == "host":
                self.assertEqual(value, "localhost")
            else:
                self.assertEqual(value, "http://127.0.0.1:9/replay", name)
        self.assertNotIn("example.com/", json.dumps(values))


class ExcludeTest(Case):
    def test_an_excluded_tool_is_never_called_and_is_reported(self):
        log = self.path("feedback.log")
        cases = write(self.path("cases.json"), {"feedback": {"exclude": REASON}})
        entry = self.entry("feedback", "feedback", env={"FAKE_FEEDBACK_LOG": log})
        info = self.record(entry, cases=cases)
        self.assertEqual(info["excluded"], [{"tool": "feedback", "reason": REASON}])
        self.assertFalse(os.path.exists(log), "the tool was called")
        lines = self.lines()
        self.assertEqual(lines[0]["excludedTools"], [{"tool": "feedback", "reason": REASON}])
        labels = [l["label"] for l in lines if l["type"] == "exchange"]
        self.assertFalse([l for l in labels if l.startswith("tools/call:feedback")])
        self.assertTrue([l for l in labels if l.startswith("tools/call:add:")])   # the others still are
        listed = [t["name"] for l in lines if l.get("label", "").startswith("tools/list")
                  for t in l["response"]["result"]["tools"]]
        self.assertIn("feedback", listed)                                           # its definition is compared

        result = self.replay(entry)
        self.assertEqual(result["summary"]["verdict"], "pass")
        self.assertEqual(result["summary"]["excludedTools"], 1)
        self.assertEqual(result["excludedTools"], [{"tool": "feedback", "reason": REASON}])
        self.assertFalse(os.path.exists(log))
        out = io.StringIO()
        cli.print_result(result, out)
        self.assertIn(f"EXCLUDED  tool feedback is never called: {REASON}", out.getvalue())
        self.assertIn("1 tool(s) excluded", out.getvalue())

        tools, problems = report.session_coverage(self.path("session.jsonl"))
        self.assertEqual(tools, 5)
        self.assertEqual(problems, [f"tool 'feedback' is excluded from the replay and never called ({REASON})"])

    def test_without_the_exclusion_the_tool_is_called(self):
        log = self.path("feedback.log")
        self.record(self.entry("feedback", "feedback", env={"FAKE_FEEDBACK_LOG": log}), twice=False)
        with open(log, encoding="utf-8") as fh:
            self.assertGreaterEqual(len(fh.readlines()), 3)   # valid and invalid calls alike

    def test_an_exclusion_needs_a_reason_and_stands_alone(self):
        for bad in ({"add": {"exclude": ""}}, {"add": {"exclude": "short"}}, {"add": {"exclude": True}},
                    {"add": {"exclude": REASON, "cases": [{"args": {"a": 1, "b": 2}}]}},
                    {"add": {"exclude": REASON}, "$sequence": [{"tool": "add", "args": {"a": 1, "b": 2}}]}):
            with self.assertRaises(HarnessError, msg=bad):
                load_cases(write(self.path("bad.json"), bad))
        cases = write(self.path("unknown.json"), {"nope": {"exclude": REASON}})
        with self.assertRaises(HarnessError):
            self.record(self.entry("plain"), cases=cases)


class KeyTest(Case):
    def test_map_strings_keys(self):
        value = {"/a/x": ["/a/y", {"/a/z": 1}], "n": 2}
        swap = lambda text: text.replace("/a", "$A")
        self.assertEqual(map_strings(value, swap), {"/a/x": ["$A/y", {"/a/z": 1}], "n": 2})
        self.assertEqual(map_strings(value, swap, keys=True), {"$A/x": ["$A/y", {"$A/z": 1}], "n": 2})

    def test_paths_used_as_keys_are_normalised(self):
        entry = self.entry("keys", "keys")
        info = self.record(entry)
        line = self.line("tools/call:tree:valid:0")
        self.assertEqual(line["response"]["result"]["structuredContent"],
                         {"${FIXTURE}/data.txt": {"in": "${FIXTURE}"}})
        self.assertNotIn("unstable", line, "two runs in two fixtures must agree once keys are normalised")
        self.assertEqual(info["unstable"], 4)   # the four calls of `info`, as without this tool
        result = self.replay(entry)
        self.assertEqual(result["summary"]["verdict"], "pass", [r for r in result["requests"] if r["diffs"]])

    def test_the_comparer_normalises_keys_on_both_sides(self):
        ctx = {"method": "tools/call", "kind": "valid", "label": "x", "tool": "t",
               "pathTokens": [("/tmp/run/fixture", "${FIXTURE}")]}
        recorded = {"result": {"structuredContent": {"${FIXTURE}/a": 1}}}
        port = {"result": {"structuredContent": {"/tmp/run/fixture/a": 1}}}
        verdict = compare(recorded, port, ctx, {})
        self.assertEqual(verdict["verdict"], "pass")
        self.assertEqual([n["name"] for n in verdict["normalisers"]], ["fixture-path"])
        other = {"result": {"structuredContent": {"/tmp/run/fixture/b": 1}}}
        self.assertEqual(compare(recorded, other, ctx, {})["verdict"], "fail")


class ArgumentOrderTest(Case):
    def test_replay_sends_arguments_in_the_recorded_order(self):
        cases = write(self.path("cases.json"),
                      '{"order": [{"args": {"zeta": 1, "alpha": 2}, "note": "not alphabetical"}]}')
        entry = self.entry("order", "order")
        self.record(entry, cases=cases)
        line = self.line("tools/call:order:valid:0")
        self.assertEqual(line["response"]["result"]["content"][0]["text"], "zeta,alpha")
        self.assertEqual(list(line["request"]["params"]["arguments"]), ["zeta", "alpha"])
        with open(self.path("session.jsonl"), encoding="utf-8") as fh:
            text = fh.read()
        self.assertIn('"arguments": {"zeta": 1, "alpha": 2}', text)
        self.assertEqual(self.lines()[0]["keyOrder"], "as-sent")
        self.assertEqual(list(line), sorted(line))   # the fields of a line itself stay sorted
        result = self.replay(entry)
        self.assertEqual(result["summary"]["verdict"], "pass", [r for r in result["requests"] if r["diffs"]])

    def test_a_session_written_with_sorted_keys_still_replays(self):
        # Sessions recorded before key order was kept: every object sorted. Cases that were written
        # in alphabetical order were sent that way, and are sent that way again.
        cases = write(self.path("cases.json"), '{"order": [{"args": {"alpha": 2, "zeta": 1}}]}')
        entry = self.entry("order", "order")
        self.record(entry, cases=cases)
        lines = self.lines()
        with open(self.path("old.jsonl"), "w", encoding="utf-8") as fh:
            for line in lines:
                line.pop("keyOrder", None)
                fh.write(json.dumps(line, sort_keys=True) + "\n")
        result = self.replay(entry, "old.jsonl")
        hand = next(r for r in result["requests"] if r["label"] == "tools/call:order:valid:0")
        self.assertEqual((hand["verdict"], hand["exact"]), ("pass", True))
        # The same file replays as it did before: only calls whose recorded order was not
        # alphabetical (auto-generated from the schema here) are asked something else.
        self.assertEqual({r["label"] for r in result["requests"] if r["verdict"] == "fail"},
                         {"tools/call:order:valid:2"})


class CaseMetaTest(Case):
    def test_a_case_can_carry_request_meta(self):
        cases = write(self.path("cases.json"), {
            "add": [{"args": {"a": 1, "b": 2}, "_meta": {"example/revalidate": True}, "note": "with meta"},
                    {"args": {"a": 2, "b": 2}, "_meta": {"progressToken": "mine"}}],
            "$sequence": [{"tool": "add", "args": {"a": 0, "b": 0}, "_meta": {"k": {"n": 1}}}]})
        entry = self.entry("plain")
        self.record(entry, cases=cases)
        meta = lambda label: self.line(label)["request"]["params"]["_meta"]
        first = meta("tools/call:add:valid:0")
        self.assertEqual(first["example/revalidate"], True)
        self.assertTrue(first["progressToken"].startswith("replay-"))
        self.assertEqual(meta("tools/call:add:valid:1"), {"progressToken": "mine"})
        self.assertEqual(meta("tools/call:add:sequence:0")["k"], {"n": 1})
        self.assertEqual(set(meta("tools/call:add:invalid-missing:0")), {"progressToken"})
        self.assertEqual(self.replay(entry)["summary"]["verdict"], "pass")
        for bad in ({"add": [{"args": {}, "_meta": "x"}]}, {"$sequence": [{"tool": "add", "_meta": 1}]}):
            with self.assertRaises(HarnessError):
                load_cases(write(self.path("bad.json"), bad))


class TimeoutTest(Case):
    def test_a_call_that_never_answers_is_recorded_as_a_timeout(self):
        entry = self.entry("hang", "hang", timeout=0.6)
        info = self.record(entry)
        self.assertEqual(info["failures"], [])
        self.assertEqual(info["timeouts"], ["tools/call:stall:valid:0"])
        self.assertTrue(info["recordedTwice"])
        self.assertEqual(self.line("tools/call:stall:valid:0")["response"], {"timeout": 0.6})
        self.assertEqual(self.lines()[-1]["timeouts"], ["tools/call:stall:valid:0"])
        labels = [l["label"] for l in self.lines() if l["type"] == "exchange"]
        self.assertEqual(labels[-1], "ping:last")                      # the run went on to the end
        self.assertIn("result", self.line("tools/call:stall:invalid-missing:0")["response"])

        result = self.replay(entry)
        self.assertEqual(result["summary"]["verdict"], "pass", [r for r in result["requests"] if r["diffs"]])
        self.assertEqual(result["summary"]["timeouts"], 1)
        stalled = next(r for r in result["requests"] if r["label"] == "tools/call:stall:valid:0")
        self.assertEqual((stalled["verdict"], stalled["timeout"], stalled["exact"]), ("pass", True, False))
        out = io.StringIO()
        cli.print_result(result, out)
        self.assertIn("1 timed out on both sides", out.getvalue())

        # A port that answers where the original never did is a difference.
        result = self.replay(self.entry("answers", "hang,answerstall", timeout=0.6))
        self.assertEqual(result["summary"]["verdict"], "fail")
        failed = [r for r in result["requests"] if r["verdict"] == "fail"]
        self.assertEqual([r["label"] for r in failed], ["tools/call:stall:valid:0"])
        self.assertEqual(failed[0]["diffs"][0]["note"], "the original timed out on this request; the port did not")
        self.assertEqual(result["summary"]["timeouts"], 0)

    def test_a_port_that_times_out_where_the_original_answered_fails(self):
        self.record(self.entry("answers", "hang,answerstall"))
        result = self.replay(self.entry("hang", "hang", timeout=0.6))
        failed = [r for r in result["requests"] if r["verdict"] == "fail"]
        self.assertEqual([r["label"] for r in failed], ["tools/call:stall:valid:0"])
        self.assertEqual(failed[0]["diffs"][0], {"path": "$", "recorded": "a response",
                                                 "port": "no response within 0.6s", "note": "port gave no response"})

    def test_the_command_line_shows_the_count(self):
        out = io.StringIO()
        with mock.patch("sys.stdout", out), mock.patch("sys.stderr", io.StringIO()):
            code = cli.main(["record", "--server-json", self.entry("hang", "hang", timeout=0.6),
                             "--out", self.path("cli.jsonl"), "--fixture", self.fixture])
        self.assertEqual(code, 0)
        self.assertIn("1 request(s) timed out and are recorded as timeouts", out.getvalue())
        self.assertIn("TIMEOUT  tools/call:stall:valid:0", out.getvalue())

    def test_over_http(self):
        entry = self.entry("hang-http", "hang", timeout=0.6, http=True)
        info = self.record(entry, twice=False)
        self.assertEqual((info["failures"], info["timeouts"]), ([], ["tools/call:stall:valid:0"]))
        self.assertEqual(self.replay(entry)["summary"]["timeouts"], 1)

    def test_a_server_that_stops_answering_altogether_stops_the_recording(self):
        with self.assertRaises(HarnessError) as caught:
            self.record(self.entry("mute", "mute", timeout=0.2))
        self.assertIn("has not answered 5 requests in a row", str(caught.exception))
        self.assertFalse(os.path.exists(self.path("session.jsonl")))

    def test_check_port_reports_timeouts(self):
        port = os.path.join(self.dir, "python", "fake")
        entry = {"command": sys.executable, "args": [FAKE], "env": {"FAKE_VARIANT": "hang"}, "timeoutSec": 0.6}
        write(os.path.join(port, "original.json"), entry)
        write(os.path.join(port, "port.json"), dict(entry, comment="the port"))
        messages = []
        result = check_port(port, log=messages.append)
        self.assertEqual((result["summary"]["verdict"], result["summary"]["timeouts"]), ("pass", 1))
        self.assertIn("1 timed out (recorded as timeouts)", messages[1])


class RunsTest(Case):
    def third(self, name):
        return self.entry(name, "third", env={"FAKE_COUNTER": self.path(f"{name}.count")})

    def test_two_runs_miss_what_a_third_one_shows(self):
        two = self.record(self.third("two"), "two.jsonl")
        self.assertEqual((two["runs"], two["recordedTwice"]), (2, True))
        self.assertNotIn("unstable", self.line("tools/call:nth:valid:0", "two.jsonl"))
        self.assertNotIn("runs", self.lines("two.jsonl")[0])           # the default header is unchanged

        three = self.record(self.third("three"), "three.jsonl", runs=3)
        self.assertEqual((three["runs"], three["recordedTwice"]), (3, True))
        self.assertEqual(three["unstable"], two["unstable"] + 1)
        self.assertEqual(self.lines("three.jsonl")[0]["runs"], 3)
        self.assertTrue(os.path.exists(self.path("three.jsonl.run3.stderr.log")))
        unstable = self.line("tools/call:nth:valid:0", "three.jsonl")["unstable"]
        self.assertEqual([(e["path"], e["prefix"], e["suffix"]) for e in unstable],
                         [("$.result.content[0].text", "", " answer")])
        # What two runs already showed keeps its marks.
        self.assertEqual([e["path"] for e in self.line("tools/call:info:valid:0", "three.jsonl")["unstable"]],
                         ["$.result.content[0].text.$json.at", "$.result.content[0].text.$json.pid"])
        # The fourth start of this server gives "a different answer": excused only in the session of three runs.
        result = replay(self.third("three"), self.path("three.jsonl"), self.path("r3.json"), self.fixture)
        self.assertEqual(result["summary"]["verdict"], "pass", [r for r in result["requests"] if r["diffs"]])
        late = self.entry("late", "third", env={"FAKE_COUNTER": write(self.path("late.count"), "7")})
        result = replay(late, self.path("two.jsonl"), self.path("r2.json"), self.fixture)
        self.assertEqual([r["label"] for r in result["requests"] if r["verdict"] == "fail"],
                         ["tools/call:nth:valid:0"])

    def test_runs_on_the_command_line(self):
        def run(*extra):
            out = io.StringIO()
            with mock.patch("sys.stdout", out), mock.patch("sys.stderr", io.StringIO()):
                code = cli.main(["record", "--server-json", self.entry("plain"), "--out", self.path("cli.jsonl"),
                                 "--fixture", self.fixture, *extra])
            return code, out.getvalue()
        self.assertIn("3 runs, 4 requests differ between them", run("--runs", "3")[1])
        self.assertIn("two runs, 4 requests differ between them", run()[1])
        self.assertIn("ONE run", run("--runs", "1")[1])
        self.assertEqual(run("--runs", "0")[0], 2)
        with self.assertRaises(SystemExit), mock.patch("sys.stderr", io.StringIO()):
            run("--once", "--runs", "3")

    def test_merging_keeps_what_every_run_agrees_on(self):
        known = [{"path": "$.a", "tokens": ["a"], "prefix": "at 2024-", "suffix": " ok"},
                 {"path": "$.n", "tokens": ["n"], "type": ["number"]},
                 {"path": "$.k", "tokens": ["k"], "absent": True}]
        found = [{"path": "$.a", "tokens": ["a"], "prefix": "at ", "suffix": " ok"},
                 {"path": "$.n", "tokens": ["n"], "type": ["null", "number"]},
                 {"path": "$.k", "tokens": ["k"], "absent": True},
                 {"path": "$.n", "tokens": ["n"], "absent": True},
                 {"path": "$.new", "tokens": ["new"], "prefix": "", "suffix": ""}]
        self.assertEqual(merge_unstable(known, found), [
            {"path": "$.a", "tokens": ["a"], "prefix": "at ", "suffix": " ok"},
            {"path": "$.n", "tokens": ["n"], "type": ["null", "number"]},
            {"path": "$.k", "tokens": ["k"], "absent": True},
            {"path": "$.n", "tokens": ["n"], "absent": True},
            {"path": "$.new", "tokens": ["new"], "prefix": "", "suffix": ""}])
        self.assertEqual(merge_unstable(None, found[:1]), found[:1])
        self.assertEqual(known[0]["prefix"], "at 2024-", "the input is not changed")


class JsonTextInstabilityTest(Case):
    """Record marks every kind of difference between two runs that replay compares inside JSON text."""

    CALL = "tools/call:shuffle:valid:0"

    def counted(self, name, variant, start=None):
        counter = self.path(f"{name}.count")
        if start is not None:
            write(counter, str(start))
        return self.entry(name, variant, env={"FAKE_COUNTER": counter})

    def failed(self, result):
        return [r["label"] for r in result["requests"] if r["verdict"] == "fail"]

    def test_key_order_that_varies_between_runs_is_marked(self):
        info = self.record(self.counted("orig", "keyorder"))
        self.assertEqual(info["failures"], [])
        marks = self.line(self.CALL)["unstable"]
        self.assertEqual([(e["path"], sorted(set(e) - {"path", "tokens"})) for e in marks],
                         [("$.result.content[0].text", ["jsonKeyOrder"]),
                          ("$.result.content[0].text.$json.pid", ["type"])])
        # Whichever order the server starts in, it matches its own recording.
        for start in (0, 1, 2, 3):
            result = self.replay(self.counted(f"again{start}", "keyorder", start))
            self.assertEqual(result["summary"]["verdict"], "pass", [r for r in result["requests"] if r["diffs"]])
            call = next(r for r in result["requests"] if r["label"] == self.CALL)
            self.assertEqual([n["name"] for n in call["normalisers"]], ["unstable-in-original"])

    def test_only_the_order_is_excused(self):
        self.record(self.counted("orig", "keyorder"))
        for start in (0, 1):
            result = self.replay(self.counted(f"wrong{start}", "keyorder,wrongvalue", start))
            self.assertEqual(self.failed(result), [self.CALL])
        # ... and so is how the text is spelled: an indented answer is not the recorded one.
        recorded = self.line(self.CALL)
        text = recorded["response"]["result"]["content"][0]["text"]
        ctx = {"method": "tools/call", "kind": "valid", "label": self.CALL, "tool": "shuffle",
               "unstable": recorded["unstable"]}
        for other, verdict in ((json.dumps(json.loads(text)), "pass"),
                               (json.dumps(dict(reversed(json.loads(text).items()))), "pass"),
                               (json.dumps(json.loads(text), indent=1), "fail"),
                               (json.dumps(json.loads(text), separators=(",", ":")), "fail")):
            port = {"result": {"content": [{"type": "text", "text": other}]}}
            self.assertEqual(compare(recorded["response"], port, ctx)["verdict"], verdict, other)

    def test_spelling_that_varies_between_runs_is_marked(self):
        self.record(self.counted("orig", "spell"))
        marks = self.line("tools/call:spell:valid:0")["unstable"]
        self.assertEqual([(e["path"], e["prefix"], e["suffix"]) for e in marks],
                         [("$.result.content[0].text", "{", "}")])
        for start in (0, 1):
            result = self.replay(self.counted(f"again{start}", "spell", start))
            self.assertEqual(result["summary"]["verdict"], "pass", [r for r in result["requests"] if r["diffs"]])

    def test_a_stable_text_gets_no_mark_and_stays_exact(self):
        self.record(self.counted("orig", "keyorder"))
        self.assertNotIn("unstable", self.line("tools/call:add:valid:0"))
        entries = unstable_entries([{"path": "$.t", "tokens": ["t"], "recorded": '{"a": 1, "b": 2}',
                                     "port": '{"a": 1, "b": 3}'}])
        self.assertEqual(entries, [{"path": "$.t.$json.b", "tokens": ["t", "$json", "b"], "type": ["number"]}])

    def test_marks_for_every_way_two_json_texts_can_differ(self):
        def marks(one, two):
            found = unstable_entries([{"path": "$.t", "tokens": ["t"], "recorded": one, "port": two}])
            sides = [{"t": one}, {"t": two}]
            for side in sides:
                apply_unstable(found, side)
            self.assertEqual(sides[0], sides[1], (one, two, found))  # what record marks, replay accepts
            return [sorted(set(e) - {"path", "tokens"})[0] + ":" + e["path"] for e in found]

        self.assertEqual(marks('{"a": 1, "b": 2}', '{"b": 2, "a": 1}'), ["jsonKeyOrder:$.t"])
        self.assertEqual(marks('{"a": 1, "b": 2}', '{"b": 3, "a": 1}'), ["jsonKeyOrder:$.t", "type:$.t.$json.b"])
        self.assertEqual(marks('[{"a": {"y": 1, "x": 2}}]', '[{"a": {"x": 2, "y": 1}}]'), ["jsonKeyOrder:$.t"])
        self.assertEqual(marks('{"a": 1}', '{"a":1}'), ["prefix:$.t"])              # separators
        self.assertEqual(marks('{"a": 1.0}', '{"a": 1}'), ["prefix:$.t"])           # the digits of a number
        self.assertEqual(marks('{"a": "\\u00e9"}', '{"a": "\u00e9"}'), ["prefix:$.t"])  # an escape
        self.assertEqual(marks('{"a": 1, "b": 2}', '{"b": 2,  "a": 1}'), ["prefix:$.t"])   # order and spacing
        self.assertEqual(marks('{"a": 1, "a": 1}', '{"a": 1}'), ["prefix:$.t"])     # a repeated key
        self.assertEqual(marks('{"t": "{\\"p\\": 1, \\"q\\": 2}"}', '{"t": "{\\"q\\": 2, \\"p\\": 1}"}'),
                         ["jsonKeyOrder:$.t.$json.t"])                              # JSON text inside JSON text
        self.assertEqual(marks('{"a": 1}', '{"a": 1, "b": 2}'), ["absent:$.t.$json.b"])

    def test_sorting_keys_keeps_the_spelling(self):
        self.assertEqual(sort_json_keys('{ "b" : 1.0,\n  "a":{"z":[ {"k":1,"j":"\\u00e9"} ],"y":null} }'),
                         '{ "a":{"y":null,"z":[ {"j":"\\u00e9","k":1} ]},\n  "b" : 1.0 }')
        for text in ("plain text", "12", '"s"', '{"a": 1} trailing', "{broken", '{"a": 1, "a": 2}', "[]", "{}"):
            self.assertEqual(sort_json_keys(text), text)

    def test_merging_keeps_a_key_order_mark_once(self):
        mark = {"path": "$.t", "tokens": ["t"], "jsonKeyOrder": True}
        self.assertEqual(merge_unstable([mark], [dict(mark)]), [mark])
        # Run 2 showed another order, run 3 another spelling: the plain-string mark is applied first.
        both = merge_unstable([mark], [{"path": "$.t", "tokens": ["t"], "prefix": "{", "suffix": "}"}])
        for text in ('{"b": 1, "a": 2}', '{"a":2,"b":1}'):
            side = {"t": text}
            apply_unstable(both, side)
            self.assertEqual(side, {"t": "{<unstable>}"})


class InstallPathAndUnstableTest(Case):
    """`server-install-path` and `unstable-in-original` on one string: the mark's kept text holds the path."""

    CALL = "tools/call:where:valid:0"

    def setUp(self):
        super().setUp()
        import shutil
        self.port_dir = os.path.join(self.dir, "elsewhere", "pkg")
        os.makedirs(self.port_dir)
        shutil.copy(FAKE, self.port_dir)
        self.original = self.entry("started-original", "where")
        self.port = write(self.path("port.json"), {
            "command": sys.executable, "args": [os.path.join(self.port_dir, "fake_server.py")],
            "env": {"FAKE_VARIANT": "where"}})

    def call(self, result):
        return next(r for r in result["requests"] if r["label"] == self.CALL)

    def check(self, name="session.jsonl"):
        result = replay(self.port, self.path(name), self.path("result.json"), self.fixture)
        self.assertEqual(result["summary"]["verdict"], "pass", [r for r in result["requests"] if r["diffs"]])
        self.assertEqual([n["name"] for n in self.call(result)["normalisers"]],
                         ["server-install-path", "unstable-in-original"])
        # The original, where it was recorded, passes the same way.
        result = replay(self.original, self.path(name), self.path("result.json"), self.fixture)
        self.assertEqual(result["summary"]["verdict"], "pass", [r for r in result["requests"] if r["diffs"]])

    def as_recorded_before(self, keep_dirs):
        """The session the harness wrote before `maskForm`: marks cut out of the answer as received."""
        lines = self.lines()
        header = lines[0]
        self.assertEqual((header.pop("maskForm"), header["serverDirs"]), ("server-dir", [HERE]))
        if not keep_dirs:
            del header["serverDirs"]
        for line in lines:
            for entry in line.get("unstable") or []:
                for key in ("prefix", "suffix"):
                    if key in entry:
                        entry[key] = entry[key].replace("${SERVER_DIR}", HERE)
        with open(self.path("old.jsonl"), "w", encoding="utf-8") as fh:
            fh.write("".join(json.dumps(line) + "\n" for line in lines))
        return "old.jsonl"

    def test_the_mark_is_written_with_the_token(self):
        self.record(self.original)
        (mark,) = self.line(self.CALL)["unstable"]
        self.assertEqual(mark["prefix"], 'Traceback: File "${SERVER_DIR}/fake_server.py", line 12, in call: request ')
        self.assertEqual(mark["suffix"], " failed (see ${SERVER_DIR})")
        self.assertIn(HERE, self.line(self.CALL)["response"]["result"]["content"][0]["text"])  # the answer is kept as it came
        self.check()

    def test_a_session_recorded_before_the_marks_had_a_form(self):
        self.record(self.original)
        self.check(self.as_recorded_before(keep_dirs=True))

    def test_a_session_recorded_before_the_directory_was_kept(self):
        # The entry in such a header is how the original was started; original.json next to
        # port.json is what says where it is.
        self.record(self.original)
        old = self.as_recorded_before(keep_dirs=False)
        write(self.path("original.json"), {"command": sys.executable, "args": ["-m", "fake"], "source": HERE})
        self.check(old)

    def test_without_the_path_rule_the_mark_alone_does_not_pass(self):
        # A port that prints another directory than its own is still a difference.
        self.record(self.original)
        stray = write(self.path("stray.json"), {
            "command": sys.executable, "args": [os.path.join(self.port_dir, "fake_server.py")],
            "env": {"FAKE_VARIANT": "where"}, "source": self.dir + "/fx"})
        result = replay(stray, self.path("session.jsonl"), self.path("result.json"), self.fixture)
        self.assertEqual([r["label"] for r in result["requests"] if r["verdict"] == "fail"][:1], [self.CALL])

    def test_where_the_original_was(self):
        self.assertEqual(recorded_server_dirs({"serverDirs": ["/a"]}, self.dir), ["/a"])
        entry = {"command": sys.executable, "args": [FAKE]}
        self.assertEqual(recorded_server_dirs({"entry": entry}, self.dir), [HERE])     # no original.json: the header's entry
        write(self.path("original.json"), {"command": "python", "args": ["-m", "x"], "source": "fx"})
        self.assertEqual(recorded_server_dirs({"entry": entry}, self.dir), [self.fixture])
        self.assertEqual(recorded_server_dirs({"entry": {"command": "python", "args": ["-m", "x"]}}, self.dir),
                         [self.fixture])

    def test_upgrading_a_mark_cuts_it_where_the_answer_is_rewritten(self):
        text = "at /srv/app/x.py and /srv/app-old/y.py: 123 in /srv/app"
        line = {"response": {"result": {"content": [{"type": "text", "text": text}]}}, "events": [],
                "unstable": [{"path": "$.result.content[0].text", "tokens": ["result", "content", 0, "text"],
                              "prefix": "at /srv/app/x.py and /srv/app-old/y.py: ", "suffix": " in /srv/app"}]}
        upgrade_marks([line], ["/srv/app"])
        self.assertEqual((line["unstable"][0]["prefix"], line["unstable"][0]["suffix"]),
                         ("at ${SERVER_DIR}/x.py and /srv/app-old/y.py: ", " in ${SERVER_DIR}"))
        self.assertEqual(rewrite_dirs("/srv/app/a /srv/app", ["/srv/app"], [0, 8, 10, 19]),
                         ("${SERVER_DIR}/a ${SERVER_DIR}", [0, 13, 15, 29]))


if __name__ == "__main__":
    unittest.main()
