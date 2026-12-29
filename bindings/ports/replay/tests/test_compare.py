import copy
import unittest

from replay.compare import RulesError, compare, diff, load_rules, parse_path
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
        for path in ("structuredContent", "isError", "_meta"):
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
    def test_same_json_different_spelling(self):
        v = compare(text('{"a": 1, "b": [1, 2]}'), text('{"b":[1,2],"a":1}'), ctx())
        self.assertEqual((v["verdict"], names(v)), ("pass", ["text-json-whitespace"]))

    def test_different_json(self):
        self.assertEqual(compare(text('{"a": 1}'), text('{"a": 2}'), ctx())["verdict"], "fail")
        self.assertEqual(compare(text('{"a": 1}'), text('{"a": "1"}'), ctx())["verdict"], "fail")

    def test_plain_text_and_scalars_are_exact(self):
        self.assertEqual(compare(text("a  b"), text("a b"), ctx())["verdict"], "fail")
        self.assertEqual(compare(text("1.0"), text("1"), ctx())["verdict"], "fail")

    def test_resource_text(self):
        a = {"result": {"contents": [{"uri": "a://b", "text": '{"a": 1}'}]}}
        b = {"result": {"contents": [{"uri": "a://b", "text": '{"a":1}'}]}}
        self.assertEqual(compare(a, b, ctx("resources/read"))["verdict"], "pass")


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
        v = compare(a, {"result": {"resources": []}}, ctx("resources/list", "list"))
        self.assertEqual((v["verdict"], names(v)), ("pass", ["absent-capability"]))
        v = compare(a, {"result": {"resources": [{"uri": "a://b", "name": "b"}]}}, ctx("resources/list", "list"))
        self.assertEqual(v["verdict"], "fail")
        v = compare({"result": {"resources": []}}, a, ctx("resources/list", "list"))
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
        v = compare(text('{"pid": 10, "ok": true}'), text('{\n "ok": true,\n "pid": 22}'), ctx(), rules)
        self.assertEqual((v["verdict"], names(v)), ("pass", ["volatile:pid"]))
        v = compare(text('{"pid": 10, "ok": true}'), text('{"pid": 22, "ok": false}'), ctx(), rules)
        self.assertEqual(v["verdict"], "fail")

    def test_ignore_path(self):
        rules = load_rules({"ignore": [{"path": "$.result.tools[*]._meta", "methods": ["tools/list"], "reason": REASON}]})
        a = {"result": {"tools": [{"name": "x", "_meta": {"fastmcp": {"tags": []}}}]}}
        b = {"result": {"tools": [{"name": "x"}]}}
        v = compare(a, b, ctx("tools/list", "list"), rules)
        self.assertEqual((v["verdict"], names(v)), ("pass", ["ignore:$.result.tools[*]._meta"]))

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


if __name__ == "__main__":
    unittest.main()
