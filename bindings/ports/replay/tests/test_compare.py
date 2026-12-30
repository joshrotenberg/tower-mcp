import copy
import json
import unittest

from replay.compare import RulesError, compare, diff, load_rules, parse_path, unstable_entries
from replay.session import summarise
from replay.schema import normalise_schema

REASON = "written reason for the test"


def ctx(method="tools/call", kind="valid", label="x", tool=None, tokens=()):
    return {"method": method, "kind": kind, "label": label, "tool": tool, "pathTokens": list(tokens)}


def names(verdict):
    return [n["name"] for n in verdict["normalisers"]]


def text(value, **extra):
    return {"result": {"content": [{"type": "text", "text": value}], **extra}}


class DiffTest(unittest.TestCase):
    def test_equal_and_key_order(self):
        self.assertEqual(diff({"a": 1, "b": [1, {"c": None}]}, {"b": [1, {"c": None}], "a": 1}), [])

    def test_numbers_by_value_but_bool_is_not_a_number(self):
        self.assertEqual(diff({"a": 1}, {"a": 1.0}), [])
        self.assertEqual(len(diff({"a": 1}, {"a": True})), 1)
        self.assertEqual(len(diff({"a": 0}, {"a": False})), 1)
        self.assertEqual(len(diff({"a": "1"}, {"a": 1})), 1)

    def test_missing_and_extra(self):
        found = diff({"a": 1}, {"b": 2})
        self.assertEqual({d["path"] for d in found}, {"$.a", "$.b"})

    def test_null_is_not_absent(self):
        self.assertEqual(len(diff({"a": None}, {})), 1)

    def test_tools_matched_by_name(self):
        a = {"result": {"tools": [{"name": "x", "d": 1}, {"name": "y", "d": 2}]}}
        b = {"result": {"tools": [{"name": "y", "d": 2}]}}
        found = diff(a, b)
        self.assertEqual([d["path"] for d in found], ["$.result.tools[name=x]"])
        self.assertEqual(found[0]["port"], "<absent>")

    def test_tool_order_is_a_difference(self):
        a = {"result": {"tools": [{"name": "x"}, {"name": "y"}]}}
        b = {"result": {"tools": [{"name": "y"}, {"name": "x"}]}}
        found = diff(a, b)
        self.assertEqual(len(found), 1)
        self.assertEqual(found[0]["note"], "order differs")

    def test_content_blocks_are_positional(self):
        a = text("a")["result"]["content"] + [{"type": "text", "text": "b"}]
        self.assertEqual(len(diff({"content": a}, {"content": list(reversed(a))})), 2)


class DefaultStrictTest(unittest.TestCase):
    def test_identical_is_exact(self):
        v = compare(text("hi"), text("hi"), ctx())
        self.assertEqual((v["verdict"], v["exact"], v["normalisers"]), ("pass", True, []))

    def test_result_text(self):
        v = compare(text("hi"), text("hi "), ctx())
        self.assertEqual(v["verdict"], "fail")
        self.assertEqual(v["diffs"][0]["path"], "$.result.content[0].text")

    def test_exact_fields(self):
        base = {"result": {"content": [{"type": "text", "text": "x"}], "structuredContent": {"a": 1},
                           "isError": False, "_meta": {"k": 1}}}
        for path, value in (("structuredContent", {"a": 2}), ("isError", True), ("_meta", {"k": 2}),
                            ("content", [{"type": "image", "data": "x", "mimeType": "image/png"}])):
            other = copy.deepcopy(base)
            other["result"][path] = value
            self.assertEqual(compare(base, other, ctx())["verdict"], "fail", path)
        for path in ("structuredContent", "_meta"):
            other = copy.deepcopy(base)
            del other["result"][path]
            self.assertEqual(compare(base, other, ctx())["verdict"], "fail", f"{path} absent")

    def test_resource_mime_type_and_prompt_role(self):
        a = {"result": {"contents": [{"uri": "a://b", "mimeType": "text/plain", "text": "x"}]}}
        b = {"result": {"contents": [{"uri": "a://b", "mimeType": "text/markdown", "text": "x"}]}}
        self.assertEqual(compare(a, b, ctx("resources/read"))["verdict"], "fail")
        a = {"result": {"messages": [{"role": "user", "content": {"type": "text", "text": "x"}}]}}
        b = {"result": {"messages": [{"role": "assistant", "content": {"type": "text", "text": "x"}}]}}
        self.assertEqual(compare(a, b, ctx("prompts/get"))["verdict"], "fail")

    def test_tool_authored_error_text_is_exact(self):
        v = compare(text("boom: x", isError=True), text("kaboom: x", isError=True), ctx(kind="valid"))
        self.assertEqual(v["verdict"], "fail")

    def test_error_turned_into_success(self):
        v = compare(text("boom", isError=True), text("boom"), ctx())
        self.assertEqual(v["verdict"], "fail")
        self.assertEqual((v["diffs"][0]["recorded"], v["diffs"][0]["port"]), ("tool-error", "result"))

    def test_rpc_error_code_and_message_exact_for_valid_calls(self):
        a = {"error": {"code": -32602, "message": "x"}}
        self.assertEqual(compare(a, {"error": {"code": -32603, "message": "x"}}, ctx())["verdict"], "fail")
        self.assertEqual(compare(a, {"error": {"code": -32602, "message": "y"}}, ctx())["verdict"], "fail")


class ServerInfoTest(unittest.TestCase):
    def init(self, caps, info=None, instructions="hi"):
        return {"result": {"protocolVersion": "2025-11-25", "capabilities": caps,
                           "serverInfo": info or {"name": "s", "version": "1"}, "instructions": instructions}}

    def check(self, a, b):
        return compare(a, b, ctx("initialize", "protocol"))

    def test_port_may_advertise_more(self):
        v = self.check(self.init({"tools": {"listChanged": False}}),
                       self.init({"tools": {"listChanged": True}, "logging": {}, "resources": {"subscribe": True}},
                                 {"name": "s", "version": "1", "title": "S"}))
        self.assertEqual(v["verdict"], "pass")
        self.assertEqual(names(v), ["server-info"])
        self.assertIn("capabilities.logging", v["normalisers"][0]["detail"])

    def test_port_may_not_advertise_fewer(self):
        v = self.check(self.init({"tools": {"listChanged": True}, "prompts": {}}), self.init({"tools": {}}))
        self.assertEqual(v["verdict"], "fail")
        self.assertEqual({d["path"] for d in v["diffs"]},
                         {"$.result.capabilities.prompts", "$.result.capabilities.tools.listChanged"})

    def test_true_to_false_is_fewer(self):
        v = self.check(self.init({"tools": {"listChanged": True}}), self.init({"tools": {"listChanged": False}}))
        self.assertEqual(v["verdict"], "fail")

    def test_name_version_instructions_protocol_must_match(self):
        base = self.init({})
        for other in (self.init({}, {"name": "t", "version": "1"}), self.init({}, {"name": "s", "version": "2"}),
                      self.init({}, instructions="other")):
            self.assertEqual(self.check(base, other)["verdict"], "fail")
        other = self.init({})
        other["result"]["protocolVersion"] = "2025-06-18"
        self.assertEqual(self.check(base, other)["verdict"], "fail")
        missing = self.init({})
        del missing["result"]["instructions"]
        self.assertEqual(self.check(base, missing)["verdict"], "fail")

    def test_server_info_field_missing_in_port(self):
        v = self.check(self.init({}, {"name": "s", "version": "1", "title": "S"}), self.init({}))
        self.assertEqual(v["verdict"], "fail")


class SchemaCosmeticTest(unittest.TestCase):
    PYDANTIC = {
        "type": "object", "title": "addArguments",
        "properties": {
            "a": {"title": "A", "type": "integer", "minimum": 0, "description": "first"},
            "who": {"$ref": "#/$defs/Person"},
            "tag": {"anyOf": [{"type": "string"}, {"type": "null"}], "default": None, "title": "Tag"},
        },
        "required": ["a", "who"],
        "$defs": {"Person": {"title": "Person", "type": "object",
                             "properties": {"name": {"title": "Name", "type": "string"}}, "required": ["name"]}},
    }
    ENGINE = {
        "$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": False,
        "properties": {
            "a": {"type": "integer", "minimum": 0, "description": "first"},
            "who": {"type": "object", "properties": {"name": {"type": "string"}}, "required": ["name"]},
            "tag": {"type": ["string", "null"], "default": None},
        },
        "required": ["who", "a"],
    }

    def tools(self, schema, **extra):
        return {"result": {"tools": [{"name": "add", "description": "d", "inputSchema": schema, **extra}]}}

    def check(self, a, b):
        return compare(self.tools(a), self.tools(b), ctx("tools/list", "list"))

    def test_cosmetic_differences_pass_and_are_reported(self):
        v = self.check(self.PYDANTIC, self.ENGINE)
        self.assertEqual(v["verdict"], "pass", v["diffs"])
        self.assertEqual(names(v), ["schema-cosmetic"])
        self.assertFalse(v["exact"])

    def test_semantic_differences_fail(self):
        def edit(fn):
            schema = copy.deepcopy(self.ENGINE)
            fn(schema)
            return schema
        changes = {
            "type": lambda s: s["properties"]["a"].update(type="number"),
            "required": lambda s: s.update(required=["a"]),
            "constraint": lambda s: s["properties"]["a"].update(minimum=1),
            "description": lambda s: s["properties"]["a"].update(description="other"),
            "default": lambda s: s["properties"]["tag"].update(default="x"),
            "nullable": lambda s: s["properties"]["tag"].update(type="string"),
            "nested required": lambda s: s["properties"]["who"].pop("required"),
            "enum": lambda s: s["properties"]["a"].update(enum=[1, 2]),
            "extra property": lambda s: s["properties"].update(z={"type": "string"}),
            "authored title": lambda s: s["properties"]["a"].update(title="Customer number"),
        }
        for label, change in changes.items():
            v = self.check(self.PYDANTIC, edit(change))
            self.assertEqual(v["verdict"], "fail", label)

    def test_missing_schema_fails(self):
        a = self.tools(self.PYDANTIC, outputSchema={"type": "object"})
        b = self.tools(self.ENGINE)
        v = compare(a, b, ctx("tools/list", "list"))
        self.assertEqual(v["verdict"], "fail")
        self.assertEqual([d["path"] for d in v["diffs"]], ["$.result.tools[name=add].outputSchema"])

    def test_description_of_tool_is_exact(self):
        a, b = self.tools(self.ENGINE), self.tools(self.ENGINE)
        b["result"]["tools"][0]["description"] = "other"
        self.assertEqual(compare(a, b, ctx("tools/list", "list"))["verdict"], "fail")

    def test_property_named_title_is_not_a_title(self):
        a = {"type": "object", "properties": {"title": {"type": "string"}}, "required": ["title"]}
        self.assertEqual(normalise_schema(a)["properties"], {"title": {"type": "string"}})
        b = {"type": "object", "properties": {}, "required": ["title"]}
        self.assertEqual(self.check(a, b)["verdict"], "fail")

    def test_recursive_ref_terminates(self):
        schema = {"$ref": "#/$defs/Node", "$defs": {"Node": {"type": "object", "properties": {
            "next": {"anyOf": [{"$ref": "#/$defs/Node"}, {"type": "null"}]}}}}}
        self.assertIn("$recursive", str(normalise_schema(schema)))

    def test_additional_properties_schema_is_kept(self):
        a = {"type": "object", "additionalProperties": {"type": "string"}}
        b = {"type": "object", "additionalProperties": {"type": "integer"}}
        self.assertEqual(self.check(a, b)["verdict"], "fail")


class TextJsonTest(unittest.TestCase):
    """`text-json-whitespace` is opt-in: how JSON text is spelled is what a client reads."""

    RULES = {"enable": [{"normaliser": "text-json-whitespace", "reason": REASON}]}

    def test_spelling_is_compared_unless_a_rule_enables_it(self):
        for a, b in (('{"a": 1, "b": [1, 2]}', '{"b":[1,2],"a":1}'), ('{\n  "a": 1\n}', '{"a":1}'),
                     ('{"a": "\\u00e9"}', '{"a": "é"}')):
            self.assertEqual(compare(text(a), text(b), ctx())["verdict"], "fail", a)
            v = compare(text(a), text(b), ctx(), load_rules(self.RULES))
            self.assertEqual((v["verdict"], names(v)), ("pass", ["text-json-whitespace"]), a)
            self.assertTrue(v["normalisers"][0]["waiver"])

    def test_different_json(self):
        rules = load_rules(self.RULES)
        self.assertEqual(compare(text('{"a": 1}'), text('{"a": 2}'), ctx(), rules)["verdict"], "fail")
        self.assertEqual(compare(text('{"a": 1}'), text('{"a": "1"}'), ctx(), rules)["verdict"], "fail")

    def test_plain_text_and_scalars_are_exact(self):
        rules = load_rules(self.RULES)
        self.assertEqual(compare(text("a  b"), text("a b"), ctx(), rules)["verdict"], "fail")
        self.assertEqual(compare(text("1.0"), text("1"), ctx(), rules)["verdict"], "fail")

    def test_resource_text(self):
        a = {"result": {"contents": [{"uri": "a://b", "text": '{"a": 1}'}]}}
        b = {"result": {"contents": [{"uri": "a://b", "text": '{"a":1}'}]}}
        self.assertEqual(compare(a, b, ctx("resources/read"))["verdict"], "fail")
        self.assertEqual(compare(a, b, ctx("resources/read"), load_rules(self.RULES))["verdict"], "pass")


class ServerInstallPathTest(unittest.TestCase):
    ORIGINAL, PORT = "/opt/venv/lib/python3.13/site-packages/pkg", "/repo/ports/pypi/py-pkg/pkg"

    def ctx(self, **extra):
        return {**ctx(), "serverDirs": {"recorded": [self.ORIGINAL], "port": [self.PORT]}, **extra}

    def trace(self, root, line=12):
        return text(f'Traceback (most recent call last):\n  File "{root}/server.py", line {line}, in run\nValueError: no',
                    isError=True)

    def test_each_side_has_its_own_directory_replaced(self):
        v = compare(self.trace(self.ORIGINAL), self.trace(self.PORT), self.ctx())
        self.assertEqual((v["verdict"], names(v)), ("pass", ["server-install-path"]))
        self.assertNotIn("waiver", v["normalisers"][0])
        self.assertFalse(v["exact"])

    def test_the_rest_of_the_text_is_compared(self):
        v = compare(self.trace(self.ORIGINAL), self.trace(self.PORT, line=13), self.ctx())
        self.assertEqual(v["verdict"], "fail")
        v = compare(text(f"{self.ORIGINAL}/a.py"), text(f"{self.PORT}/b.py"), self.ctx())
        self.assertEqual(v["verdict"], "fail")

    def test_only_the_whole_directory_is_a_prefix(self):
        for tail in ("2/server.py", "-old/server.py", ".bak/server.py", "_x"):
            v = compare(text(self.ORIGINAL + tail), text(self.PORT + tail), self.ctx())
            self.assertEqual(v["verdict"], "fail", tail)
        for tail in ("", "/", "/a/b.py:3", "\"", ": gone", ")"):
            v = compare(text(self.ORIGINAL + tail), text(self.PORT + tail), self.ctx())
            self.assertEqual(v["verdict"], "pass", tail)

    def test_parent_and_unrelated_directories_are_not_touched(self):
        v = compare(text("/opt/venv/lib/python3.13/site-packages/other/x.py"),
                    text("/repo/ports/pypi/py-pkg/other/x.py"), self.ctx())
        self.assertEqual(v["verdict"], "fail")
        v = compare(text("/opt/venv/bin/python"), text("/repo/bin/python"), self.ctx())
        self.assertEqual(v["verdict"], "fail")

    def test_a_port_that_names_the_originals_directory_still_differs(self):
        # The port answers with the ORIGINAL's path (it would be running the original's code).
        v = compare(self.trace(self.ORIGINAL), self.trace(self.ORIGINAL), self.ctx())
        self.assertEqual((v["verdict"], v["exact"]), ("pass", True))
        v = compare(text(f"{self.PORT}/a.py"), text(f"{self.ORIGINAL}/a.py"), self.ctx())
        self.assertEqual(v["verdict"], "fail")

    def test_object_keys_and_structured_content(self):
        a = {"result": {"structuredContent": {f"{self.ORIGINAL}/a.py": {"file": f"{self.ORIGINAL}/a.py"}}}}
        b = {"result": {"structuredContent": {f"{self.PORT}/a.py": {"file": f"{self.PORT}/a.py"}}}}
        v = compare(a, b, self.ctx())
        self.assertEqual((v["verdict"], names(v)), ("pass", ["server-install-path"]))

    def test_nothing_without_directories(self):
        v = compare(self.trace(self.ORIGINAL), self.trace(self.PORT), ctx())
        self.assertEqual((v["verdict"], names(v)), ("fail", []))

    def test_directories_come_from_the_entry(self):
        import os
        import tempfile
        from replay.session import server_dirs
        with tempfile.TemporaryDirectory() as tmp:
            tmp = os.path.realpath(tmp)
            os.makedirs(os.path.join(tmp, "port", "pkg"))
            os.makedirs(os.path.join(tmp, "upstream", "site-packages", "pkg"))
            script = os.path.join(tmp, "port", "pkg", "server.py")
            open(script, "w").close()
            entry_dir = os.path.join(tmp, "port")
            self.assertEqual(server_dirs({"command": "python", "source": "pkg"}, entry_dir),
                             [os.path.join(tmp, "port", "pkg")])
            self.assertEqual(server_dirs({"command": "python", "source": "pkg/server.py"}, entry_dir),
                             [os.path.join(tmp, "port", "pkg")])
            self.assertEqual(server_dirs({"command": "python", "source": "../upstream/site-packages/pkg"}, entry_dir),
                             [os.path.join(tmp, "upstream", "site-packages", "pkg")])
            # No "source": the directory of the script the entry runs.
            self.assertEqual(server_dirs({"command": "python", "args": ["-u", "${ENTRY_DIR}/pkg/server.py"]}, entry_dir),
                             [os.path.join(tmp, "port", "pkg")])
            # Unknown: a module run by name, a script inside the fixture, a source that is not there.
            self.assertEqual(server_dirs({"command": "python", "args": ["-m", "pkg"]}, entry_dir), [])
            self.assertEqual(server_dirs({"command": "python", "args": ["${FIXTURE}/run.py"]}, entry_dir), [])
            self.assertEqual(server_dirs({"command": "python", "source": "missing"}, entry_dir), [])
            # A symbolic link is known under both names.
            os.symlink(os.path.join(tmp, "port", "pkg"), os.path.join(tmp, "port", "link"))
            self.assertEqual(server_dirs({"command": "python", "source": "link"}, entry_dir),
                             sorted([os.path.join(tmp, "port", "link"), os.path.join(tmp, "port", "pkg")]))


class ValidationTextTest(unittest.TestCase):
    A = text("1 validation error for call[add]\na\n  Missing required argument", isError=True)
    B = text("missing property 'a'", isError=True)

    def test_wording_may_differ_for_invalid_arguments(self):
        v = compare(self.A, self.B, ctx(kind="invalid-missing"))
        self.assertEqual((v["verdict"], names(v)), ("pass", ["validation-error-text"]))

    def test_not_for_valid_calls(self):
        self.assertEqual(compare(self.A, self.B, ctx(kind="valid"))["verdict"], "fail")

    def test_kind_mismatch_fails(self):
        rpc = {"error": {"code": -32602, "message": "missing property 'a'"}}
        for a, b in ((self.A, rpc), (rpc, self.A), (self.A, text("fine")), (text("fine"), self.A)):
            v = compare(a, b, ctx(kind="invalid-type"))
            self.assertEqual(v["verdict"], "fail")
            self.assertEqual(v["diffs"][0]["path"], "$")

    def test_kind_mismatch_with_rule(self):
        rpc = {"error": {"code": -32602, "message": "missing property 'a'"}}
        rules = load_rules({"kindMismatch": [{"kinds": ["invalid-type"], "recorded": "tool-error",
                                              "port": "rpc-error", "reason": REASON}]})
        v = compare(self.A, rpc, ctx(kind="invalid-type"), rules)
        self.assertEqual((v["verdict"], names(v)), ("pass", ["error-kind"]))
        self.assertEqual(v["normalisers"][0]["reason"], REASON)
        self.assertEqual(compare(self.A, rpc, ctx(kind="invalid-missing"), rules)["verdict"], "fail")
        self.assertEqual(compare(rpc, self.A, ctx(kind="invalid-type"), rules)["verdict"], "fail")

    def test_rpc_errors_need_the_same_code(self):
        a = {"error": {"code": -32602, "message": "Invalid params: a", "data": {"x": 1}}}
        b = {"error": {"code": -32602, "message": "a is required"}}
        v = compare(a, b, ctx(kind="invalid-missing"))
        self.assertEqual((v["verdict"], names(v)), ("pass", ["validation-error-text"]))
        b["error"]["code"] = -32600
        self.assertEqual(compare(a, b, ctx(kind="invalid-missing"))["verdict"], "fail")

    def test_other_fields_of_a_rejection_stay_exact(self):
        b = copy.deepcopy(self.B)
        b["result"]["structuredContent"] = {"x": 1}
        self.assertEqual(compare(self.A, b, ctx(kind="invalid-missing"))["verdict"], "fail")


class OtherBuiltinsTest(unittest.TestCase):
    def test_fixture_path(self):
        v = compare(text("wrote ${FIXTURE}/a.txt"), text("wrote /tmp/replay-1/fixture/a.txt"),
                    ctx(tokens=[("/tmp/replay-1/fixture", "${FIXTURE}")]))
        self.assertEqual((v["verdict"], names(v)), ("pass", ["fixture-path"]))

    def test_absent_capability(self):
        a = {"error": {"code": -32601, "message": "Method not found"}}
        for method, field in (("resources/list", "resources"), ("resources/templates/list", "resourceTemplates")):
            without = {**ctx(method, "list"), "originalCapabilities": {"tools": {}}}
            v = compare(a, {"result": {field: []}}, without)
            self.assertEqual((v["verdict"], names(v)), ("pass", ["absent-capability"]))
            advertised = {**ctx(method, "list"), "originalCapabilities": {"tools": {}, "resources": {}}}
            self.assertEqual(compare(a, {"result": {field: []}}, advertised)["verdict"], "fail",
                             "an original that advertises the capability must be matched exactly")
            self.assertEqual(compare(a, {"result": {field: []}}, ctx(method, "list"))["verdict"], "fail",
                             "unknown capabilities are not assumed absent")
        without = {**ctx("resources/list", "list"), "originalCapabilities": {}}
        v = compare(a, {"result": {"resources": [{"uri": "a://b", "name": "b"}]}}, without)
        self.assertEqual(v["verdict"], "fail")
        v = compare({"result": {"resources": []}}, a, without)
        self.assertEqual(v["verdict"], "fail")

    def test_opaque_cursor(self):
        a = {"result": {"tools": [], "nextCursor": "abc"}}
        v = compare(a, {"result": {"tools": [], "nextCursor": "xyz"}}, ctx("tools/list", "list"))
        self.assertEqual((v["verdict"], names(v)), ("pass", ["opaque-cursor"]))
        self.assertEqual(compare(a, {"result": {"tools": []}}, ctx("tools/list", "list"))["verdict"], "fail")

    def test_events_are_ordered_and_counted(self):
        def call(*progress):
            return {**text("ok"), "events": [{"type": "notification", "method": "notifications/progress",
                                              "params": {"progress": p}} for p in progress]}
        self.assertEqual(compare(call(1, 2), call(1, 2), ctx())["verdict"], "pass")
        self.assertEqual(compare(call(1, 2), call(2, 1), ctx())["verdict"], "fail")
        self.assertEqual(compare(call(1, 2), call(1), ctx())["verdict"], "fail")
        self.assertEqual(compare(call(1, 2), call(), ctx())["verdict"], "fail")
        for mode, other, expected in (("unordered", call(2, 1), "pass"), ("unordered", call(1), "fail"),
                                      ("presence", call(5), "pass"), ("presence", call(), "fail"),
                                      ("ignore", call(), "pass")):
            rules = load_rules({"notifications": [{"mode": mode, "reason": REASON,
                                                   "notificationMethods": ["notifications/progress"]}]})
            v = compare(call(1, 2), other, ctx(), rules)
            self.assertEqual(v["verdict"], expected, mode)
            if expected == "pass":
                self.assertEqual(names(v), [f"notifications:{mode}"])


class RulesTest(unittest.TestCase):
    def test_reason_is_mandatory(self):
        for bad in ({"volatile": [{"name": "t", "regex": "x"}]},
                    {"volatile": [{"name": "t", "regex": "x", "reason": ""}]},
                    {"volatile": [{"name": "t", "regex": "x", "reason": "todo"}]},
                    {"ignore": [{"path": "$.result._meta"}]},
                    {"skip": [{"labels": "x"}]},
                    {"enable": [{"normaliser": "list-order"}]}):
            with self.assertRaises(RulesError, msg=bad):
                load_rules(bad)

    def test_unknown_things_are_refused(self):
        for bad in ({"forgive": []}, {"enable": [{"normaliser": "anything-goes", "reason": REASON}]},
                    {"volatile": [{"name": "t", "regex": "(", "reason": REASON}]},
                    {"volatile": [{"name": "t", "regex": "x", "path": "$.a", "reason": REASON}]},
                    {"volatile": [{"name": "t", "regex": "x", "reason": REASON, "bogus": 1}]},
                    {"ignore": [{"path": "$", "reason": REASON}]},
                    {"skip": [{"reason": REASON}]},
                    {"kindMismatch": [{"kinds": ["valid"], "recorded": "tool-error", "port": "result", "reason": REASON}]},
                    {"kindMismatch": [{"recorded": "tool-error", "port": "result", "reason": REASON}]},
                    {"notifications": [{"mode": "whatever", "reason": REASON}]}):
            with self.assertRaises(RulesError, msg=bad):
                load_rules(bad)

    def test_volatile_regex(self):
        rules = load_rules({"volatile": [{"name": "timestamp", "regex": r"\d{4}-\d\d-\d\dT[\d:]+Z", "reason": REASON}]})
        v = compare(text("at 2024-01-01T00:00:00Z ok"), text("at 2026-12-29T10:00:00Z ok"), ctx(), rules)
        self.assertEqual((v["verdict"], names(v)), ("pass", ["volatile:timestamp"]))
        self.assertEqual(v["normalisers"][0]["reason"], REASON)
        v = compare(text("at 2024-01-01T00:00:00Z ok"), text("at 2026-12-29T10:00:00Z no"), ctx(), rules)
        self.assertEqual(v["verdict"], "fail")
        self.assertEqual(v["diffs"][0]["recorded"], "at <timestamp> ok")

    def test_volatile_not_reported_when_unused(self):
        rules = load_rules({"volatile": [{"name": "timestamp", "regex": r"\d{4}", "reason": REASON}]})
        v = compare(text("at 2024"), text("at 2024"), ctx(), rules)
        self.assertEqual((v["verdict"], v["exact"], names(v)), ("pass", True, []))

    def test_volatile_path_and_scope(self):
        rules = load_rules({"volatile": [{"name": "id", "path": "$.result.structuredContent.items[*].id",
                                          "tools": ["make"], "reason": REASON}]})
        a = {"result": {"structuredContent": {"items": [{"id": "a1", "n": 1}, {"id": "a2", "n": 2}]}}}
        b = {"result": {"structuredContent": {"items": [{"id": "b1", "n": 1}, {"id": "b2", "n": 2}]}}}
        self.assertEqual(compare(a, b, ctx(tool="make"), rules)["verdict"], "pass")
        self.assertEqual(compare(a, b, ctx(tool="other"), rules)["verdict"], "fail")
        c = copy.deepcopy(b)
        del c["result"]["structuredContent"]["items"][1]["id"]
        self.assertEqual(compare(a, c, ctx(tool="make"), rules)["verdict"], "fail", "masking never hides absence")

    def test_volatile_path_into_json_text(self):
        rules = load_rules({"volatile": [{"name": "pid", "path": "$.result.content[0].text.$json.pid", "reason": REASON}]})
        v = compare(text('{"pid": 10, "ok": true}'), text('{"pid": 22, "ok": true}'), ctx(), rules)
        self.assertEqual((v["verdict"], names(v)), ("pass", ["volatile:pid"]))
        # The rule excuses the value, not how the text around it is written.
        v = compare(text('{"pid": 10, "ok": true}'), text('{\n "ok": true,\n "pid": 22}'), ctx(), rules)
        self.assertEqual(v["verdict"], "fail")
        spelling = load_rules({"volatile": rules["volatile"],
                               "enable": [{"normaliser": "text-json-whitespace", "reason": REASON}]})
        v = compare(text('{"pid": 10, "ok": true}'), text('{\n "ok": true,\n "pid": 22}'), ctx(), spelling)
        self.assertEqual((v["verdict"], sorted(names(v))), ("pass", ["text-json-whitespace", "volatile:pid"]))
        v = compare(text('{"pid": 10, "ok": true}'), text('{"pid": 22, "ok": false}'), ctx(), rules)
        self.assertEqual(v["verdict"], "fail")

    def test_ignore_path(self):
        rules = load_rules({"ignore": [{"path": "$.result.tools[*]._meta", "methods": ["tools/list"], "reason": REASON}]})
        a = {"result": {"tools": [{"name": "x", "_meta": {"owner": "billing"}}]}}
        b = {"result": {"tools": [{"name": "x"}]}}
        v = compare(a, b, ctx("tools/list", "list"), rules)
        self.assertEqual((v["verdict"], names(v)), ("pass", ["ignore:$.result.tools[*]._meta"]))
        self.assertTrue(v["normalisers"][0]["waiver"])

    def test_opt_in_normalisers(self):
        a = {"result": {"tools": [{"name": "x"}, {"name": "y"}]}}
        b = {"result": {"tools": [{"name": "y"}, {"name": "x"}]}}
        rules = load_rules({"enable": [{"normaliser": "list-order", "reason": REASON}]})
        self.assertEqual(compare(a, b, ctx("tools/list", "list"))["verdict"], "fail")
        self.assertEqual(names(compare(a, b, ctx("tools/list", "list"), rules)), ["list-order"])
        rules = load_rules({"enable": [{"normaliser": "trailing-whitespace", "reason": REASON}]})
        self.assertEqual(compare(text("a \nb\n"), text("a\nb"), ctx(), rules)["verdict"], "pass")
        self.assertEqual(compare(text(" a"), text("a"), ctx(), rules)["verdict"], "fail")

    def test_paths(self):
        self.assertEqual(parse_path("$.a[0].b[*].*"), ["a", 0, "b", "*", "*"])
        for bad in ("a.b", "$", "$..a", "$.a[", "$.a.$json"):
            with self.assertRaises(RulesError, msg=bad):
                parse_path(bad)


class FingerprintTest(unittest.TestCase):
    def test_is_error_false_is_the_default(self):
        for a, b in ((text("x", isError=False), text("x")), (text("x"), text("x", isError=False))):
            v = compare(a, b, ctx())
            self.assertEqual((v["verdict"], names(v)), ("pass", ["default-isError-false"]))
        for a, b in ((text("x", isError=True), text("x")), (text("x", isError=True), text("x", isError=False)),
                     (text("x"), text("x", isError=True)), (text("x", isError=False), text("x", isError=True))):
            self.assertEqual(compare(a, b, ctx())["verdict"], "fail")
        self.assertEqual(compare(text("x", isError=None), text("x"), ctx())["verdict"], "fail")

    def test_fastmcp_meta(self):
        a = {"result": {"content": [], "_meta": {"fastmcp": {"wrap_result": True}}}}
        v = compare(a, {"result": {"content": []}}, ctx())
        self.assertEqual((v["verdict"], names(v)), ("pass", ["framework-fingerprint"]))
        a = {"result": {"tools": [{"name": "t", "_meta": {"fastmcp": {"tags": []}, "owner": "me"}}]}}
        b = {"result": {"tools": [{"name": "t", "_meta": {"owner": "me"}}]}}
        self.assertEqual(compare(a, b, ctx("tools/list", "list"))["verdict"], "pass")
        b = {"result": {"tools": [{"name": "t"}]}}
        v = compare(a, b, ctx("tools/list", "list"))
        self.assertEqual(v["verdict"], "fail", "the server's own _meta is not a fingerprint")
        self.assertEqual(v["diffs"][0]["path"], "$.result.tools[name=t]._meta")
        a = {"result": {"content": [], "fastmcp": {"x": 1}}}
        self.assertEqual(compare(a, {"result": {"content": []}}, ctx())["verdict"], "fail", "only inside _meta")

    def test_x_fastmcp_schema_keys_only(self):
        def tools(schema):
            return {"result": {"tools": [{"name": "t", "inputSchema": {"type": "object"}, "outputSchema": schema}]}}
        wrapped = {"type": "object", "properties": {"result": {"type": "integer"}}, "required": ["result"],
                   "x-fastmcp-wrap-result": True}
        plain = {k: v for k, v in wrapped.items() if not k.startswith("x-")}
        v = compare(tools(wrapped), tools(plain), ctx("tools/list", "list"))
        self.assertEqual((v["verdict"], names(v)), ("pass", ["framework-fingerprint"]))
        missing = tools(plain)
        del missing["result"]["tools"][0]["outputSchema"]
        self.assertEqual(compare(tools(wrapped), missing, ctx("tools/list", "list"))["verdict"], "fail",
                         "the output schema itself must be reproduced")
        other = dict(plain, **{"x-vendor-thing": 1})
        self.assertEqual(compare(tools(other), tools(plain), ctx("tools/list", "list"))["verdict"], "fail")

    def test_task_support_forbidden_is_the_default(self):
        def tools(**extra):
            return {"result": {"tools": [{"name": "t", "inputSchema": {"type": "object"}, **extra}]}}
        v = compare(tools(execution={"taskSupport": "forbidden"}), tools(), ctx("tools/list", "list"))
        self.assertEqual((v["verdict"], names(v)), ("pass", ["framework-fingerprint"]))
        for value in ({"taskSupport": "optional"}, {"taskSupport": "required"}, {"taskSupport": "forbidden", "x": 1}):
            self.assertEqual(compare(tools(execution=value), tools(), ctx("tools/list", "list"))["verdict"], "fail")
        v = compare(tools(title="T"), tools(), ctx("tools/list", "list"))
        self.assertEqual(v["verdict"], "fail", "tool title stays strict")

    def test_ui_extension_only_without_ui_resources(self):
        def init(caps):
            return {"result": {"protocolVersion": "2025-11-25", "capabilities": caps,
                               "serverInfo": {"name": "s", "version": "1"}}}
        a = init({"tools": {}, "extensions": {"io.modelcontextprotocol/ui": {}}})
        b = init({"tools": {}})
        no_ui = {**ctx("initialize", "protocol"), "originalHasUiResources": False}
        v = compare(a, b, no_ui)
        self.assertEqual((v["verdict"], names(v)), ("pass", ["framework-fingerprint"]))
        self.assertEqual(compare(a, b, {**no_ui, "originalHasUiResources": True})["verdict"], "fail")
        self.assertEqual(compare(a, b, ctx("initialize", "protocol"))["verdict"], "fail", "unknown is not assumed")
        other = init({"tools": {}, "extensions": {"io.modelcontextprotocol/ui": {}, "com.example/x": {}}})
        self.assertEqual(compare(other, b, no_ui)["verdict"], "fail", "other extensions stay strict")

    def test_structured_content_wrapping_and_log_shape_stay_strict(self):
        a = {"result": {"content": [{"type": "text", "text": "3"}], "structuredContent": {"result": 3}}}
        self.assertEqual(compare(a, text("3"), ctx())["verdict"], "fail")
        log = {"type": "notification", "method": "notifications/message"}
        a = {**text("ok"), "events": [{**log, "params": {"level": "info", "data": {"msg": "hi", "extra": None}}}]}
        b = {**text("ok"), "events": [{**log, "params": {"level": "info", "data": "hi"}}]}
        self.assertEqual(compare(a, b, ctx())["verdict"], "fail")


class UnstableTest(unittest.TestCase):
    def entries(self, one, two):
        return unstable_entries(diff({"result": one}, {"result": two}, toks=[]))

    def check(self, one, two, port, expected):
        ctx_ = {**ctx(), "unstable": self.entries(one, two)}
        v = compare({"result": one}, {"result": port}, ctx_)
        self.assertEqual(v["verdict"], expected, v["diffs"])
        if expected == "pass":
            self.assertEqual(names(v), ["unstable-in-original"])

    def test_only_the_changing_token_is_excused(self):
        one = {"content": [{"type": "text", "text": "job 1798586410 done in s"}]}
        two = {"content": [{"type": "text", "text": "job 1798586422 done in s"}]}
        entry = self.entries(one, two)[0]
        self.assertEqual((entry["prefix"], entry["suffix"]), ("job ", " done in s"), "widened to the whole number")
        self.check(one, two, {"content": [{"type": "text", "text": "job 2000000000 done in s"}]}, "pass")
        self.check(one, two, {"content": [{"type": "text", "text": "job 2000000000 done in ms"}]}, "fail")
        self.check(one, two, {"content": [{"type": "text", "text": "task 2000000000 done in s"}]}, "fail")

    def test_texts_that_share_no_whole_token_are_excused_as_a_whole_and_only_once_seen(self):
        # server-everything draws one of eight log lines; seven read "<Level>-level message" and one
        # "Alert level-message". Two runs that drew two of the seven excuse only "<token> message"...
        def note(text):
            return {"content": [{"type": "text", "text": text}]}
        entry = self.entries(note("Info-level message"), note("Error-level message"))[0]
        self.assertEqual((entry["prefix"], entry["suffix"]), ("", " message"))
        self.check(note("Info-level message"), note("Error-level message"), note("Debug-level message"), "pass")
        self.check(note("Info-level message"), note("Error-level message"), note("Alert level-message"), "fail")
        # ...and a run that drew the odd one leaves no shared whole token: the string is excused whole.
        entry = self.entries(note("Info-level message"), note("Alert level-message"))[0]
        self.assertEqual((entry["prefix"], entry["suffix"]), ("", ""), "the shared letters of a token are not kept")
        self.check(note("Info-level message"), note("Alert level-message"), note("Debug-level message"), "pass")
        self.check(note("Info-level message"), note("Alert level-message"), note("anything at all"), "pass")
        # More runs only ever shorten what is kept (record --runs N).
        from replay.session import merge_unstable
        merged = merge_unstable(self.entries(note("Info-level message"), note("Error-level message")),
                                self.entries(note("Info-level message"), note("Alert level-message")))
        self.assertEqual([(e["prefix"], e["suffix"]) for e in merged], [("", "")])

    def test_a_changing_field_inside_json_text_does_not_excuse_how_the_text_is_spelled(self):
        def block(at, **style):
            return {"content": [{"type": "text", "text": json.dumps({"at": at, "name": "é", "n": [1, 2]}, **style)}]}
        for style in ({}, {"indent": 2}, {"separators": (",", ":")}, {"ensure_ascii": False}):
            one, two = block(1798586410, **style), block(1798586422, **style)
            self.assertEqual(self.entries(one, two)[0]["path"], "$.result.content[0].text.$json.at")
            self.check(one, two, block(2000000000, **style), "pass")
            for other in ({"indent": 4}, {"separators": (", ", ":")}, {"indent": 2, "ensure_ascii": False}):
                if other != style:
                    self.check(one, two, block(2000000000, **other), "fail")
        # Whatever the spelling, the characters around the changing value are compared as they are.
        odd = lambda at, t="0.000032": {"content": [{"type": "text", "text": '{"at" :%d,\t"t":%s, "s":"\\u00e9"}' % (at, t)}]}  # noqa: E731
        self.check(odd(1), odd(2), odd(3), "pass")
        self.check(odd(1), odd(2), odd(3, "3.2e-05"), "fail")
        self.check(odd(1), odd(2), {"content": [{"type": "text", "text": '{"at" :3,\t"t":0.000032, "s":"é"}'}]}, "fail")

    def test_iso_timestamps_are_widened_whole(self):
        entry = self.entries({"at": "2026-12-29T23:04:08Z!"}, {"at": "2026-12-29T23:04:09Z!"})[0]
        self.assertEqual((entry["prefix"], entry["suffix"]), ("", "!"))

    def test_json_text_is_entered(self):
        one = {"content": [{"type": "text", "text": '{"id": "aaa", "unit": "s", "n": 1}'}]}
        two = {"content": [{"type": "text", "text": '{"id": "bbb", "unit": "s", "n": 2}'}]}
        self.assertEqual([e["path"] for e in self.entries(one, two)],
                         ["$.result.content[0].text.$json.id", "$.result.content[0].text.$json.n"])
        self.check(one, two, {"content": [{"type": "text", "text": '{"id": "zzz", "unit": "s", "n": 9}'}]}, "pass")
        self.check(one, two, {"content": [{"type": "text", "text": '{"id": "zzz", "unit": "ms", "n": 9}'}]}, "fail")
        self.check(one, two, {"content": [{"type": "text", "text": '{"id": "zzz", "unit": "s", "n": "9"}'}]}, "fail")
        self.check(one, two, {"content": [{"type": "text", "text": '{"id":"zzz","unit":"s","n":9}'}]}, "fail")

    def test_other_paths_stay_exact(self):
        one = {"structuredContent": {"id": 1, "items": [{"v": 1}, {"v": 2}]}}
        two = {"structuredContent": {"id": 2, "items": [{"v": 1}, {"v": 2}]}}
        self.check(one, two, {"structuredContent": {"id": 3, "items": [{"v": 1}, {"v": 2}]}}, "pass")
        self.check(one, two, {"structuredContent": {"id": 3, "items": [{"v": 1}, {"v": 3}]}}, "fail")
        self.check(one, two, {"structuredContent": {"items": [{"v": 1}, {"v": 2}]}}, "fail")

    def test_key_present_in_one_run_only(self):
        one, two = {"structuredContent": {"a": 1, "cached": True}}, {"structuredContent": {"a": 1}}
        self.check(one, two, {"structuredContent": {"a": 1}}, "pass")
        self.check(one, two, {"structuredContent": {"a": 2}}, "fail")

    def test_stable_requests_get_no_excuse(self):
        v = compare(text("a 1"), text("a 2"), {**ctx(), "unstable": None})
        self.assertEqual(v["verdict"], "fail")


class UnknownToolTest(unittest.TestCase):
    SHAPES = {"recorded": '{"result": {"content": [{"text": "Unknown tool: <tool>", "type": "text"}], "isError": true}}',
              "port": '{"result": {"content": [{"text": "no tool named <tool>", "type": "text"}], "isError": true}}'}

    def ctx(self, kind="invalid-missing"):
        return {**ctx(kind=kind, tool="add"), "unknownTool": self.SHAPES}

    def test_bad_arguments_is_not_unknown_tool(self):
        v = compare(text("a: field required", isError=True), text("no tool named add", isError=True), self.ctx())
        self.assertEqual(v["verdict"], "fail")
        self.assertEqual((v["diffs"][0]["recorded"], v["diffs"][0]["port"]), ("arguments rejected", "unknown tool"))
        v = compare(text("Unknown tool: add", isError=True), text("a is required", isError=True), self.ctx())
        self.assertEqual(v["verdict"], "fail")

    def test_same_kind_of_rejection_still_passes(self):
        v = compare(text("a: field required", isError=True), text("a is required", isError=True), self.ctx())
        self.assertEqual((v["verdict"], names(v)), ("pass", ["validation-error-text"]))
        v = compare(text("Unknown tool: add", isError=True), text("no tool named add", isError=True), self.ctx())
        self.assertEqual(v["verdict"], "pass")


class WaiverTest(unittest.TestCase):
    RULE = {"name": "n", "regex": r"\d+", "reason": REASON}

    def test_rule_that_was_not_needed_is_not_a_waiver(self):
        rules = load_rules({"volatile": [self.RULE]})
        ctx_ = {**ctx(), "unstable": unstable_entries(diff(text("job 1 ok"), text("job 2 ok"), toks=[]))}
        v = compare(text("job 1 ok"), text("job 3 ok"), ctx_, rules)
        self.assertEqual((v["verdict"], names(v)), ("pass", ["unstable-in-original"]))

    def test_needed_rule_is_a_waiver_even_when_written_twice(self):
        for rules in ({"volatile": [self.RULE]}, {"volatile": [self.RULE, dict(self.RULE, name="again")]}):
            v = compare(text("job 1 ok"), text("job 3 ok"), ctx(), load_rules(rules))
            self.assertEqual(v["verdict"], "pass")
            self.assertTrue(any(n.get("waiver") for n in v["normalisers"]), rules)

    def test_two_rules_that_are_both_needed(self):
        rules = load_rules({"volatile": [self.RULE, {"name": "w", "regex": "(red|blue)", "reason": REASON}]})
        v = compare(text("job 1 red"), text("job 2 blue"), ctx(), rules)
        self.assertEqual((v["verdict"], names(v)), ("pass", ["volatile:n", "volatile:w"]))

    def test_summary_states(self):
        def req(verdict, normalisers=(), **extra):
            return {"label": "l", "verdict": verdict, "normalisers": list(normalisers), **extra}
        builtin = {"name": "schema-cosmetic", "detail": "d"}
        waiver = {"name": "ignore:$.x", "detail": "d", "reason": REASON, "waiver": True}
        self.assertEqual(summarise([req("pass", [builtin])])["verdict"], "pass")
        s = summarise([req("pass", [builtin, waiver]), req("pass", [waiver])])
        self.assertEqual((s["verdict"], s["pass"]), ("pass-with-waivers", True))
        self.assertEqual(s["waivers"], [{"rule": "ignore:$.x", "reason": REASON, "requests": ["l", "l"]}])
        s = summarise([req("pass"), req("skipped", reason=REASON)])
        self.assertEqual((s["verdict"], s["waivers"][0]["rule"]), ("pass-with-waivers", "skip"))
        self.assertEqual(summarise([req("pass", [waiver]), req("fail")])["verdict"], "fail")
        self.assertEqual(summarise([])["verdict"], "fail")
        v = compare({"error": {"code": -32602, "message": "m"}}, text("m", isError=True), ctx(kind="unknown-tool"),
                    load_rules({"kindMismatch": [{"kinds": ["unknown-tool"], "recorded": "rpc-error",
                                                  "port": "tool-error", "reason": REASON}]}))
        self.assertTrue(v["normalisers"][0]["waiver"], "kindMismatch is a waiver")


if __name__ == "__main__":
    unittest.main()
