"""What ports of real mcp 1.x servers needed from `tower_mcp.mcp.server.fastmcp`
(found porting the calculator, chroma, postgres, powerpoint and dbt servers)."""

import dataclasses
import json
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(__file__))

from test_api import Running  # noqa: E402

from tower_mcp import _compat  # noqa: E402
from tower_mcp.mcp.server.fastmcp import Context, FastMCP  # noqa: E402
from tower_mcp.mcp.types import EmbeddedResource, ImageContent, TextContent  # noqa: E402

try:
    import pydantic  # noqa: F401
except ImportError:
    pydantic = None
NEEDS_PYDANTIC = unittest.skipIf(pydantic is None, "needs pydantic, as the servers that do this have it")


class Emu(int):
    pass


def tools_only():
    server = FastMCP("one", version="1.30.0")

    @server.tool()
    def width() -> dict:
        return {"width": Emu(914400)}

    @server.tool()
    def blocks(text: str) -> list[TextContent | ImageContent | EmbeddedResource]:
        return [TextContent(type="text", text=text)]

    return server


class Served(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.running = Running(cls.build())
        cls.client = cls.running.client()

    @classmethod
    def tearDownClass(cls):
        cls.running.stop()


class EmptyLists(Served):
    build = staticmethod(tools_only)

    def test_a_tools_only_server_advertises_and_lists_the_rest_empty(self):
        capabilities = self.client.init["capabilities"]
        self.assertIn("resources", capabilities)
        self.assertIn("prompts", capabilities)
        self.assertEqual(self.client.request("resources/list")["resources"], [])
        self.assertEqual(self.client.request("resources/templates/list")["resourceTemplates"], [])
        self.assertEqual(self.client.request("prompts/list")["prompts"], [])

    def test_int_subclass_is_its_number(self):
        result = self.client.call("width")
        self.assertEqual(json.loads(result["content"][0]["text"]), {"width": 914400})

    def test_content_blocks_annotation_publishes_the_content_schema(self):
        listed = {t["name"]: t for t in self.client.request("tools/list")["tools"]}["blocks"]
        schema = listed["outputSchema"]
        self.assertEqual(schema["required"], ["result"])
        self.assertEqual(sorted(schema["$defs"]), [
            "Annotations", "BlobResourceContents", "EmbeddedResource", "ImageContent", "TextContent",
            "TextResourceContents"])
        result = self.client.call("blocks", {"text": "hi"})
        self.assertEqual(result["content"], [{"type": "text", "text": "hi"}])
        self.assertEqual(result["structuredContent"],
                         {"result": [{"type": "text", "text": "hi", "annotations": None, "_meta": None}]})


LEGACY = """
from tower_mcp.mcp.server.fastmcp import FastMCP
server = FastMCP("old", version="1.6.0")

@server.tool()
def count() -> int:
    return 3

@server.tool()
def opaque() -> dict:
    return {"value": object}

server.run()
"""


class Before110(unittest.TestCase):
    """A server that states an mcp version before 1.10 (structured output) and
    1.7 (protocol 2025-03-26) behaves as that version did. Over stdio: the
    engine's HTTP transport refuses the session once `initialize` has answered
    a revision the engine does not speak."""

    def test_legacy_results_and_handshake(self):
        import subprocess
        requests = [
            {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}},
            {"jsonrpc": "2.0", "method": "notifications/initialized"},
            {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
            {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "count", "arguments": {}}},
            {"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "opaque", "arguments": {}}},
        ]
        done = subprocess.run([sys.executable, "-c", LEGACY], input="".join(json.dumps(r) + "\n" for r in requests),
                              capture_output=True, text=True, timeout=30,
                              env={**os.environ, "PYTHONPATH": os.pathsep.join(sys.path)})
        answers = {m["id"]: m["result"] for m in map(json.loads, done.stdout.splitlines()) if "id" in m}
        self.assertEqual(answers[1]["protocolVersion"], "2024-11-05")
        self.assertTrue(all("outputSchema" not in t for t in answers[2]["tools"]))
        self.assertEqual(answers[3], {"content": [{"type": "text", "text": "3"}], "isError": False})
        # What JSON cannot hold is written with str(), as 1.6 did.
        self.assertEqual(answers[4]["content"][0]["text"], "{'value': <class 'object'>}")
        self.assertNotIn("structuredContent", answers[4])


class Reaching(unittest.TestCase):
    @NEEDS_PYDANTIC
    def test_import_paths_of_the_internals(self):
        from tower_mcp.mcp.server.fastmcp.tools.base import Tool  # noqa: F401
        from tower_mcp.mcp.server.fastmcp.utilities.func_metadata import ArgModelBase  # noqa: F401

    def test_import_paths_mirror_the_sdk(self):
        from tower_mcp.mcp.server.fastmcp.exceptions import ToolError  # noqa: F401
        from tower_mcp.mcp.server.fastmcp.prompts import base  # noqa: F401
        from tower_mcp.mcp.server.fastmcp.utilities.types import Image  # noqa: F401
        from tower_mcp.mcp.server.lowlevel.server import LifespanResultT
        from tower_mcp.mcp.server.transport_security import TransportSecuritySettings  # noqa: F401
        from tower_mcp.mcp.types import ContentBlock, Tool as ListedTool  # noqa: F401
        self.assertIs(FastMCP[LifespanResultT], FastMCP)
        self.assertIsNotNone(Context)

    def test_settings_reach_the_http_options(self):
        from tower_mcp.mcp.server.transport_security import TransportSecuritySettings
        server = FastMCP("http", host="127.0.0.1", port=1)
        server.settings.port = 8123
        server.settings.transport_security = TransportSecuritySettings(
            enable_dns_rebinding_protection=True, allowed_hosts=["example.org:*", "127.0.0.1:8123"])
        http = server._options_for("http", {})
        self.assertEqual(http["port"], 8123)
        self.assertEqual(http["allowed_hosts"], ["example.org", "127.0.0.1:8123"])

    def test_assigned_signature_is_the_tools(self):
        import inspect
        server = FastMCP("sig")

        def inner(context: object, query: str, limit: int = 5) -> str:
            return f"{query}:{limit}"

        def wrapper(*args, **kwargs):
            return inner(None, *args, **kwargs)

        params = [p for p in inspect.signature(inner).parameters.values() if p.name != "context"]
        wrapper.__signature__ = inspect.Signature(params, return_annotation=str)
        wrapper.__name__ = "search"
        server.add_tool(wrapper, name="search")
        schema = server._tools[0][0]["inputSchema"]
        self.assertEqual(sorted(schema["properties"]), ["limit", "query"])
        self.assertEqual(schema["required"], ["query"])

    def test_dataclass_field_with_a_factory_is_required_in_the_output_schema(self):
        @dataclasses.dataclass
        class Pages:
            pages: list[str] = dataclasses.field(default_factory=list)
            version: str | None = None

        schema, mode = _compat.SDK1Conventions().output(Pages)
        self.assertEqual((schema["required"], mode), (["pages"], 1))
        schema, _ = _compat.SDKConventions().output(Pages)
        self.assertNotIn("required", schema)

    @NEEDS_PYDANTIC
    def test_tool_objects_parameters_and_argument_model_in_place(self):
        server = FastMCP("managed")

        @server.tool()
        def scale(value: float, factor: int = 2) -> str:
            return f"{value * factor}"

        tool = server._tool_manager.get_tool("scale")
        model = tool.fn_metadata.arg_model
        model.model_config["extra"] = "forbid"
        model.model_rebuild(force=True)
        tool.parameters = {**tool.parameters, "additionalProperties": False}
        self.assertIs(server._tools[0][0]["inputSchema"]["additionalProperties"], False)
        call = server._tools[0][1][0]
        self.assertEqual(call({"value": 2}), "4.0")
        with self.assertRaises(Exception) as caught:
            call({"value": 2, "other": 1})
        self.assertIn("Extra inputs are not permitted", str(caught.exception))
        # JSON in a string is decoded unless the parameter is exactly `str`, as in the SDK.
        @server.tool()
        def note(text: str, extra: str | None = None) -> str:
            return f"{text} {extra}"

        server._tool_manager.get_tool("note").fn_metadata.arg_model
        call = server._tools[1][1][0]
        self.assertEqual(call({"text": "[1]", "extra": "x"}), "[1] x")
        with self.assertRaises(Exception) as caught:
            call({"text": "a", "extra": "{\"k\": 1}"})
        self.assertIn("Input should be a valid string [type=string_type, input_value={'k': 1}, input_type=dict]",
                      str(caught.exception))
        # Another server takes the Tool objects over.
        other = FastMCP("other", tools=server._tool_manager.list_tools())
        self.assertEqual([spec["name"] for spec, _, _ in other._tools], ["scale", "note"])

    def test_get_context_outside_a_request(self):
        with self.assertRaises(ValueError):
            FastMCP("ctx").get_context().request_context


def overriding():
    inner = FastMCP("inner")

    @inner.tool()
    def double(n: int) -> int:
        """Twice n."""
        return n * 2

    class Mine(FastMCP):
        async def list_tools(self):
            return [t for t in await super().list_tools() if t.name != "hidden"]

        async def call_tool(self, name, arguments):
            if name != "double":
                raise ValueError(f"Unknown or unavailable tool: {name}")
            self.get_context().request_context  # available inside a request
            return await super().call_tool(name, arguments)

    server = Mine("outer", version="1.30.0", tools=inner._tool_manager.list_tools())

    @server.tool()
    def hidden() -> str:
        return "no"

    return server


@NEEDS_PYDANTIC
class OverriddenRequests(Served):
    """A subclass that overrides `list_tools` / `call_tool` answers those requests."""

    build = staticmethod(overriding)

    def test_list_is_the_subclass(self):
        listed = self.client.request("tools/list")["tools"]
        self.assertEqual([t["name"] for t in listed], ["double"])
        self.assertEqual(listed[0]["description"], "Twice n.")
        self.assertEqual(listed[0]["inputSchema"]["required"], ["n"])

    def test_call_goes_through_the_subclass(self):
        result = self.client.call("double", {"n": 4})
        self.assertEqual(result["content"], [{"type": "text", "text": "8"}])
        self.assertEqual(result["structuredContent"], {"result": 8})
        refused = self.client.call("hidden")
        self.assertEqual((refused["isError"], refused["content"][0]["text"]),
                         (True, "Unknown or unavailable tool: hidden"))
        failed = self.client.call("double", {"n": "x"})
        self.assertTrue(failed["isError"])
        self.assertTrue(failed["content"][0]["text"].startswith("Error executing tool double: 1 validation error"))


if __name__ == "__main__":
    unittest.main()
