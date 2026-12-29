import unittest

from replay.synth import expand_template, invalid_cases, synth, valid_cases


class SynthTest(unittest.TestCase):
    def test_types_and_constraints(self):
        schema = {"type": "object", "required": ["s", "i", "n", "b", "arr", "e", "when", "obj", "bounded", "even"],
                  "properties": {
                      "s": {"type": "string", "minLength": 10, "maxLength": 12},
                      "i": {"type": "integer", "minimum": 5},
                      "n": {"type": "number", "exclusiveMinimum": 0, "maximum": 0.75},
                      "b": {"type": "boolean"},
                      "arr": {"type": "array", "items": {"type": "integer"}, "minItems": 2},
                      "e": {"enum": ["red", "green"]},
                      "when": {"type": "string", "format": "date-time"},
                      "obj": {"type": "object", "properties": {"x": {"type": "integer"}, "y": {"type": "string"}},
                              "required": ["x"]},
                      "bounded": {"type": "integer", "minimum": 3, "maximum": 3},
                      "even": {"type": "integer", "multipleOf": 4},
                      "optional": {"type": "string", "default": "dflt"},
                  }}
        value = synth(schema)
        self.assertTrue(10 <= len(value["s"]) <= 12)
        self.assertEqual(value["i"], 5)
        self.assertTrue(0 < value["n"] <= 0.75)
        self.assertIs(value["b"], True)
        self.assertEqual(value["arr"], [1, 1])
        self.assertEqual(value["e"], "red")
        self.assertEqual(value["when"], "2024-01-15T10:30:00Z")
        self.assertEqual(value["obj"], {"x": 1})
        self.assertEqual(value["bounded"], 3)
        self.assertEqual(value["even"] % 4, 0)
        self.assertNotIn("optional", value)
        self.assertEqual(synth(schema, everything=True)["optional"], "dflt")
        self.assertEqual(synth(schema, everything=True)["obj"], {"x": 1, "y": "replay"})

    def test_refs_and_unions(self):
        schema = {"type": "object", "required": ["p", "u", "c"], "$defs": {"P": {"type": "object", "required": ["k"],
                  "properties": {"k": {"const": "fixed"}}}},
                  "properties": {"p": {"$ref": "#/$defs/P"}, "u": {"anyOf": [{"type": "null"}, {"type": "integer"}]},
                                 "c": {"allOf": [{"type": "object", "required": ["a"], "properties": {"a": {"type": "boolean"}}}]}}}
        self.assertEqual(synth(schema), {"p": {"k": "fixed"}, "u": 1, "c": {"a": True}})

    def test_recursive_schema_terminates(self):
        schema = {"$ref": "#/$defs/N", "$defs": {"N": {"type": "object", "required": ["next"],
                  "properties": {"next": {"$ref": "#/$defs/N"}}}}}
        synth(schema, everything=True)

    def test_valid_cases_are_distinct(self):
        schema = {"type": "object", "properties": {"a": {"type": "string"}, "b": {"type": "integer"}}, "required": ["a"]}
        self.assertEqual([c["args"] for c in valid_cases(schema)], [{"a": "replay"}, {"a": "replay", "b": 1}])
        self.assertEqual(len(valid_cases({"type": "object"})), 1)
        self.assertEqual(valid_cases(None)[0]["args"], {})

    def test_invalid_cases_always_at_least_two(self):
        schemas = [
            {"type": "object", "properties": {"a": {"type": "string"}, "b": {"type": "integer"}}, "required": ["a", "b"]},
            {"type": "object", "properties": {"a": {"type": "string"}}},
            {"type": "object", "properties": {"a": {"type": "string"}, "b": {"type": "boolean"}}},
            {"type": "object", "properties": {}},
            {"type": "object"},
            {},
            {"type": "object", "properties": {"a": {}}, "required": ["a"]},
        ]
        for schema in schemas:
            base = valid_cases(schema)[0]["args"]
            cases = invalid_cases(schema, base)
            self.assertGreaterEqual(len(cases), 2, schema)
            self.assertEqual(len({k for k, _, _ in cases} | {str(a) for _, a, _ in cases}) >= 2, True)

    def test_invalid_missing_and_type(self):
        schema = {"type": "object", "properties": {"a": {"type": "string"}, "b": {"type": "integer"}}, "required": ["a", "b"]}
        cases = invalid_cases(schema, {"a": "x", "b": 2})
        self.assertEqual(cases[0][:2], ("invalid-missing", {"b": 2}))
        self.assertEqual(cases[1][0], "invalid-type")
        self.assertEqual(cases[1][1], {"a": {"replay": "wrong-type"}, "b": 2})

    def test_invalid_from_partial_base_keeps_other_required(self):
        schema = {"type": "object", "properties": {"a": {"type": "string"}, "b": {"type": "integer"}}, "required": ["a", "b"]}
        cases = invalid_cases(schema, {})
        self.assertEqual(cases[0][1], {"b": 1})

    def test_no_schema_falls_back(self):
        kinds = [k for k, _, _ in invalid_cases({}, {})]
        self.assertEqual(kinds, ["invalid-extra", "invalid-shape"])

    def test_templates(self):
        self.assertEqual(expand_template("notes://{name}"), "notes://replay")
        self.assertEqual(expand_template("a://{x}/{y}", {"x": "1"}), "a://1/replay")
        self.assertEqual(expand_template("a://b{?q,r}"), "a://b?q=replay&r=replay")
        self.assertEqual(expand_template("file:///{+path}"), "file:///replay")


if __name__ == "__main__":
    unittest.main()
