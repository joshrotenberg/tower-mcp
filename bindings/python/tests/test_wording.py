"""What a client reads character for character: validation errors and JSON text.

The shim's own validator must refuse a call in the words pydantic uses, because a server
that came from FastMCP or the SDK and does not import pydantic itself is validated by it.

The comparison with pydantic itself runs only where pydantic is installed; the fixed
expectations run everywhere.

    .venv/bin/python -m unittest tests.test_wording -v
"""

import enum
import os
import sys
import unittest
from typing import Any, Literal, Optional, Union

sys.path.insert(0, os.path.dirname(__file__))

from tower_mcp import _compat  # noqa: E402

try:
    import pydantic
except ImportError:
    pydantic = None


class Color(enum.Enum):
    R = "r"
    G = "g"


class Level(enum.IntEnum):
    A = 1
    B = 2


def target(s: str, i: int = 0, fl: float = 0.0, b: bool = False, l: list = [], ls: list[str] = [],  # noqa: E741,B006
           d: dict = {}, di: dict[str, int] = {}, o: Optional[str] = None, u: Union[str, int] = 0,  # noqa: B006
           uo: Union[int, list[str], None] = None, lit: Literal["a", "b"] = "a", lit3: Literal["a", "b", 3] = "a",
           lit1: Literal["only"] = "only", e: Color = Color.R, n: Level = Level.A, a: Any = None, x=None,
           st: set[int] = set(), oi: Optional[int] = None, ol: Optional[list[str]] = None,  # noqa: B006
           od: Optional[dict[str, Any]] = None, ld: list[dict] = []):  # noqa: B006
    pass


CASES = [
    {}, {"s": 1}, {"s": None}, {"s": {"replay": "wrong-type"}}, {"s": 1.5}, {"s": True},
    {"s": "x", "i": "abc"}, {"s": "x", "i": 1.5}, {"s": "x", "i": [1]}, {"s": "x", "i": None},
    {"s": "x", "i": "12abc"}, {"s": "x", "i": float("inf")},
    {"s": "x", "fl": "abc"}, {"s": "x", "fl": []}, {"s": "x", "fl": None},
    {"s": "x", "b": "not-a-boolean"}, {"s": "x", "b": 2}, {"s": "x", "b": []}, {"s": "x", "b": 1.5},
    {"s": "x", "b": None}, {"s": "x", "b": "maybe" * 20},
    {"s": "x", "l": "not-an-array"}, {"s": "x", "l": {"a": 1}}, {"s": "x", "ls": [1, "a", None]},
    {"s": "x", "d": "q"}, {"s": "x", "d": [1]}, {"s": "x", "di": {"a": "z"}}, {"s": "x", "ld": [1]},
    {"s": "x", "o": 5}, {"s": "x", "oi": "q"}, {"s": "x", "ol": "q"}, {"s": "x", "od": "q"},
    {"s": "x", "u": [1]}, {"s": "x", "uo": "zz"}, {"s": "x", "uo": {"a": 1}},
    {"s": "x", "lit": "c"}, {"s": "x", "lit3": "c"}, {"s": "x", "lit1": "c"},
    {"s": "x", "e": "z"}, {"s": "x", "n": 7}, {"s": "x", "n": "q"},
    {"s": "x", "st": "q"},
    {"s": "x", "zzz": 1, "yyy": "long" * 30},
    {"s": 1, "i": "a", "b": "q"}, {"i": "a"}, {"i": "5"}, {"i": "5", "b": "yes", "zzz": 1},
    {"s": ["a" * 10] * 10}, {"s": {"k" * 30: "v" * 30}}, {"s": 12345678901234567890123456789012345678901234567890123456789},
]


def own(conv, fn, name=None):
    """The validator the shim builds when the program has not imported pydantic."""
    held = _compat._pydantic
    _compat._pydantic = lambda: None
    try:
        return _compat.Arguments(fn, (), conv, name=name)
    finally:
        _compat._pydantic = held


def refusal(arguments, conv, name, args, **kwargs):
    try:
        arguments.validate(dict(args))
    except _compat.Invalid as e:
        return conv.invalid_arguments(name, e, **kwargs)
    return None


class OwnWordingTest(unittest.TestCase):
    def setUp(self):
        self.version = _compat._installed_cache.get("pydantic")
        _compat._installed_cache["pydantic"] = "2.14.4"
        self.loaded = sys.modules.pop("pydantic", None)

    def tearDown(self):
        _compat._installed_cache["pydantic"] = self.version
        if self.loaded is not None:
            sys.modules["pydantic"] = self.loaded

    def test_fastmcp(self):
        conv = _compat.FastMCPConventions()
        arguments = own(conv, target)
        self.assertEqual(
            refusal(arguments, conv, "target", {"title": "Fresh", "author": "Bob"}),
            "3 validation errors for call[target]\n"
            "s\n"
            "  Missing required argument [type=missing_argument, input_value={'title': 'Fresh', 'author': 'Bob'}, input_type=dict]\n"
            "    For further information visit https://errors.pydantic.dev/2.14/v/missing_argument\n"
            "title\n"
            "  Unexpected keyword argument [type=unexpected_keyword_argument, input_value='Fresh', input_type=str]\n"
            "    For further information visit https://errors.pydantic.dev/2.14/v/unexpected_keyword_argument\n"
            "author\n"
            "  Unexpected keyword argument [type=unexpected_keyword_argument, input_value='Bob', input_type=str]\n"
            "    For further information visit https://errors.pydantic.dev/2.14/v/unexpected_keyword_argument")
        self.assertEqual(
            refusal(arguments, conv, "target", {"s": "x", "b": "not-a-boolean"}),
            "1 validation error for call[target]\n"
            "b\n"
            "  Input should be a valid boolean, unable to interpret input [type=bool_parsing, input_value='not-a-boolean', input_type=str]\n"
            "    For further information visit https://errors.pydantic.dev/2.14/v/bool_parsing")

    def test_sdk_names_a_model_and_says_field_required(self):
        conv = _compat.SDK1Conventions()
        arguments = own(conv, target)
        self.assertEqual(
            refusal(arguments, conv, "tool", {"extra": 1}, function="target"),
            "Error executing tool tool: 1 validation error for targetArguments\n"
            "s\n"
            "  Field required [type=missing, input_value={'extra': 1}, input_type=dict]\n"
            "    For further information visit https://errors.pydantic.dev/2.14/v/missing")

    def test_hidden_input(self):
        conv = _compat.SDKConventions()
        self.assertTrue(conv.hide_input_in_errors)
        self.assertEqual(
            refusal(own(conv, target), conv, "target", {"s": 1}),
            "Error executing tool target: 1 validation error for targetArguments\n"
            "s\n"
            "  Input should be a valid string [type=string_type]\n"
            "    For further information visit https://errors.pydantic.dev/2.14/v/string_type")

    def test_the_library_itself_keeps_its_short_text(self):
        conv = _compat.Conventions()
        self.assertEqual(refusal(own(conv, target), conv, "target", {"s": 1}), "s: Input should be a valid string")

    def test_no_pydantic_installed_means_no_pydantic_text(self):
        _compat._installed_cache["pydantic"] = None
        conv = _compat.FastMCPConventions()
        self.assertEqual(refusal(own(conv, target), conv, "target", {}), "s: Missing required argument")

    def test_sent_values_are_shown_not_converted_ones(self):
        conv = _compat.FastMCPConventions()
        text = refusal(own(conv, lambda i: None), conv, "f", {})
        self.assertIn("input_value={}", text)

        def two(i: int, s: str):
            pass
        text = refusal(own(conv, two), conv, "two", {"i": "5"})
        self.assertIn("input_value={'i': '5'}, input_type=dict", text)


@unittest.skipIf(pydantic is None, "pydantic is not installed")
class AgainstPydanticTest(unittest.TestCase):
    """Every case, worded by the shim's own validator and by pydantic."""

    def setUp(self):
        _compat._installed_cache.pop("pydantic", None)

    def compare(self, conv, real, title_name, **kwargs):
        arguments = own(conv, target)
        for case in CASES:
            with self.subTest(case=case):
                try:
                    real(dict(case))
                    expected = None
                except pydantic.ValidationError as e:
                    expected = conv.invalid_arguments(title_name, e, **kwargs)
                self.assertEqual(refusal(arguments, conv, title_name, case, **kwargs), expected)

    def test_fastmcp_function_adapter(self):
        conv = _compat.FastMCPConventions()
        self.compare(conv, pydantic.TypeAdapter(target).validate_python, "target")

    def test_sdk_argument_model(self):
        for conv in (_compat.SDK1Conventions(), _compat.SDKConventions()):
            with_pydantic = _compat.Arguments(target, (), conv, name="target")
            self.compare(conv, with_pydantic.validate, "target")


class FunctionNameTest(unittest.TestCase):
    """FastMCP names the function in `call[...]`, the SDK in `<function>Arguments`; `@tool(name=...)`
    can make either differ from the tool's name."""

    def setUp(self):
        self.version = _compat._installed_cache.get("pydantic")
        _compat._installed_cache["pydantic"] = "2.14.4"

    def tearDown(self):
        _compat._installed_cache["pydantic"] = self.version

    def refused(self, conv):
        def original_fn(q: str):
            return q
        server = type("Server", (), {"_conv": conv})()
        _, handler = _compat.register_tool(server, original_fn, name="renamed")
        with self.assertRaises(Exception) as raised:
            handler[0]({})
        return str(raised.exception).splitlines()[0]

    def test_fastmcp(self):
        self.assertEqual(self.refused(_compat.FastMCPConventions()), "1 validation error for call[original_fn]")

    def test_sdk(self):
        self.assertEqual(self.refused(_compat.SDK1Conventions()),
                         "Error executing tool renamed: 1 validation error for original_fnArguments")


class JsonTextTest(unittest.TestCase):
    """How each framework writes a value that is not a string, measured on the installed originals."""

    VALUE = {"b": [1, 2], "a": "é"}

    def test_per_framework(self):
        compact, indented = '{"b":[1,2],"a":"é"}', '{\n  "b": [\n    1,\n    2\n  ],\n  "a": "é"\n}'
        for conv, expected in ((_compat.FastMCPConventions(), compact), (_compat.FastMCP3Conventions(), compact),
                               (_compat.SDKConventions(), compact), (_compat.SDK22Conventions(), indented),
                               (_compat.SDK23Conventions(), indented), (_compat.SDK1Conventions(), indented),
                               (_compat.SDK1LegacyConventions(), '{"b": [1, 2], "a": "\\u00e9"}')):
            with self.subTest(conv=type(conv).__name__):
                self.assertEqual(conv.json(self.VALUE), expected)

    def test_floats_are_written_as_pydantic_writes_them(self):
        held = sys.modules.pop("pydantic_core", None)
        try:
            values = [0.1, 1.5, 1e15, 1e16, 1.5e16, 1e22, 1.25e-7, 1e-5, 3.2e-05, 1e-6, -2.5e-5, -1e-7, 123456.789, 1e-4,
                      0.000123, 5e-324, 1.7976931348623157e308, 100.0, -0.0]
            for indent in (None, 2):
                own_text = _compat.json_text({"é e-5 e+1": values, "n": [1, True, None, "1e-07"]}, indent)
                self.assertIn("0.000032", own_text)
                self.assertIn('"1e-07"', own_text)
                for wrong in ("3.2e-05", "1e-06", "1.25e-07"):
                    self.assertNotIn(wrong, own_text)
                if held is not None:
                    self.assertEqual(
                        own_text, held.to_json({"é e-5 e+1": values, "n": [1, True, None, "1e-07"]}, indent=indent).decode())
            if held is not None:
                import random
                rng = random.Random(7)
                many = [rng.uniform(-1, 1) * 10 ** rng.randint(-30, 30) for _ in range(5000)]
                self.assertEqual(_compat.json_text(many), held.to_json(many).decode())
        finally:
            if held is not None:
                sys.modules["pydantic_core"] = held

    def test_fastmcp_resource_text_is_json_dumps(self):
        self.assertEqual(_compat.FastMCPConventions().resource_text(self.VALUE), '{"b": [1, 2], "a": "\\u00e9"}')

    def test_fastmcp_3_template_mime_follows_the_value(self):
        conv = _compat.FastMCP3Conventions()
        self.assertEqual(conv.template_mime("x", "application/json"), "text/plain")
        self.assertEqual(conv.template_mime(b"x", "text/plain"), "application/octet-stream")
        self.assertEqual(conv.template_mime({"a": 1}, "text/plain"), "application/json")
        with self.assertRaises(TypeError) as raised:
            conv.template_mime([1], "text/plain")
        self.assertEqual(str(raised.exception),
                         "contents[0] must be ResourceContent, got int. Use ResourceContent(1) to wrap the value.")

    def test_schema_keywords_are_in_pydantic_order(self):
        def f(a: Optional[int] = None, b: str = "x"):
            pass
        schema = own(_compat.FastMCPConventions(), f).schema
        self.assertEqual(list(schema), ["additionalProperties", "properties", "type"])
        self.assertEqual(list(schema["properties"]), ["a", "b"])
        self.assertEqual(list(schema["properties"]["a"]), sorted(schema["properties"]["a"]))
        self.assertEqual(list(_compat.wrap_schema({"type": "integer"})), ["properties", "required", "type"])


class InstalledVersionTest(unittest.TestCase):
    def test_read_from_dist_info_without_importing(self):
        import tempfile
        with tempfile.TemporaryDirectory() as root:
            os.makedirs(os.path.join(root, "somedist-1.2.3.dist-info"))
            sys.path.insert(0, root)
            try:
                self.assertEqual(_compat.installed_version("somedist"), "1.2.3")
                self.assertIsNone(_compat.installed_version("some"))
                self.assertNotIn("somedist", sys.modules)
            finally:
                sys.path.remove(root)
                _compat._installed_cache.pop("somedist", None)
                _compat._installed_cache.pop("some", None)


if __name__ == "__main__":
    unittest.main()
