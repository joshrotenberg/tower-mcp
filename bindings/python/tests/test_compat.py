"""Output schemas, argument coercion, and the conventions of FastMCP and of
the official Python SDK (`tower_mcp.fastmcp`, `tower_mcp.mcpserver`).

Run from ``bindings/python``::

    .venv/bin/python -m unittest discover -s tests -v

The comparisons with pydantic run only where pydantic is installed.
"""

import dataclasses
import datetime
import decimal
import enum
import inspect
import json
import os
import pathlib
import subprocess
import sys
import typing
import unittest
import uuid

sys.path.insert(0, os.path.dirname(__file__))

from _client import RpcError  # noqa: E402
from test_api import Running  # noqa: E402

from tower_mcp import Context, McpError, Server, ToolError, _compat  # noqa: E402
from tower_mcp.fastmcp import Context as FContext, FastMCP, Image  # noqa: E402
from tower_mcp.fastmcp.exceptions import ResourceError  # noqa: E402
from tower_mcp.fastmcp.prompts import Message  # noqa: E402
from tower_mcp.fastmcp.tools import ToolResult  # noqa: E402
from tower_mcp.fastmcp.utilities.types import File  # noqa: E402
from tower_mcp.types import ImageContent, TextContent  # noqa: E402
from tower_mcp.mcpserver import Context as SContext, FastMCP as SDK1, MCPServer  # noqa: E402

try:
    import pydantic
except ImportError:
    pydantic = None


class Color(enum.Enum):
    RED = "red"
    BLUE = "blue"


@dataclasses.dataclass
class Point:
    x: int
    y: int = 0


class Movie(typing.TypedDict):
    title: str
    year: int


def tools(client):
    return {t["name"]: t for t in client.request("tools/list")["tools"]}


def log_messages(client, count, timeout=3.0):
    """The first `count` log notifications of a session, from its GET stream."""
    import time
    deadline = time.monotonic() + timeout
    while True:
        found = [n["params"] for n in client.notifications if n["method"] == "notifications/message"]
        if len(found) >= count or time.monotonic() > deadline:
            return found
        time.sleep(0.01)


def wrapped(schema):
    return {"type": "object", "properties": {"result": schema}, "required": ["result"]}


class Served(unittest.TestCase):
    """A server per class, built by `build()`."""

    @classmethod
    def setUpClass(cls):
        cls.running = Running(cls.build())
        cls.client = cls.running.client()

    @classmethod
    def tearDownClass(cls):
        cls.running.stop()

    def ok(self, name, arguments=None):
        """A successful result, without the `isError: false` the frameworks write."""
        result = self.client.call(name, arguments)
        self.assertIs(result.pop("isError", None), False, result)
        return result

    def error_text(self, name, arguments=None):
        result = self.client.call(name, arguments)
        self.assertTrue(result.get("isError"), result)
        return result["content"][0]["text"]


def fastmcp_server():
    mcp = FastMCP("compat", version="9.9.9", instructions="hi")

    @mcp.tool
    def zeta(text: str) -> str:
        """Echo.

        Args:
            text: What to echo.

        Returns:
            The text.
        """
        return text

    @mcp.tool()
    def add_numbers(a: int, b: int = 1) -> int:
        return a + b

    @mcp.tool("renamed", annotations={"title": "From Annotations", "readOnlyHint": True})
    def original_name(flag: bool) -> bool:
        return flag

    @mcp.tool(title="Given")
    def titled() -> float:
        return 1.5

    @mcp.tool
    def as_dict() -> dict:
        return {"a": 1}

    @mcp.tool
    def typed_dict() -> dict[str, int]:
        return {"a": 1}

    @mcp.tool
    def point(p: Point) -> Point:
        return Point(p.x + 1, p.y)

    @mcp.tool
    def numbers(n: int) -> list[int]:
        return list(range(n))

    @mcp.tool
    def nothing() -> None:
        return None

    @mcp.tool
    def unannotated(x):
        return {"x": x}

    @mcp.tool
    def bare_list() -> list:
        return [1, "a"]

    @mcp.tool
    def picture() -> Image:
        return Image(data=b"\x89PNG", format="png")

    @mcp.tool
    def mixed() -> list:
        return ["text", Image(data=b"x", format="gif")]

    @mcp.tool
    def paint(color: Color, when: datetime.date, where: pathlib.Path, tags: typing.Optional[list[str]] = None) -> str:
        return f"{color.name} {when.year} {where.name} {tags}"

    @mcp.tool
    def tool_error() -> str:
        raise ToolError("as written")

    @mcp.tool
    def other_error() -> str:
        raise ValueError("boom")

    @mcp.tool
    def rpc_error() -> str:
        raise McpError(-32001, "custom")

    @mcp.tool
    def whole() -> ToolResult:
        return ToolResult(content="shown", structured_content={"n": 1}, meta={"k": "v"})

    @mcp.tool
    def blocks():
        return [TextContent(type="text", text="a"), ImageContent(type="image", data="eA==", mimeType="image/png")]

    @mcp.tool
    def attachment() -> File:
        return File(data=b"a,b", format="csv", name="table")

    @mcp.tool(output_schema=None)
    def no_schema() -> int:
        return 3

    @mcp.tool(output_schema={"type": "object", "properties": {"n": {"type": "integer"}}})
    def own_schema() -> dict:
        return {"n": 3}

    @mcp.tool
    async def logs(ctx: FContext) -> str:
        await ctx.info("hello", extra={"k": 1})
        await ctx.log("careful", level="warning", logger_name="app")
        await ctx.report_progress(1, 2, "half")
        await ctx.set_state("seen", 1)
        return f"{type(ctx.request_id).__name__} {await ctx.get_state('seen')}"

    @mcp.tool
    async def reads(ctx: FContext) -> str:
        result = await ctx.read_resource("res://{}".format("static"))
        return result.contents[0].content

    @mcp.resource("res://static")
    def static() -> str:
        """Static text."""
        return "static text"

    @mcp.resource("res://data")
    def data() -> dict:
        return {"a": [1, 2]}

    @mcp.resource("res://bytes")
    def raw() -> bytes:
        return b"\x00\x01"

    @mcp.resource("res://broken")
    def broken() -> str:
        raise ValueError("bad read")

    @mcp.resource("res://refused")
    def refused() -> str:
        raise ResourceError("refused as written")

    @mcp.resource("item://{kind}/{ident}")
    def item(kind: str, ident: int) -> dict:
        return {"kind": kind, "ident": ident}

    @mcp.prompt
    def ask(topic: str, depth: int = 1) -> str:
        """Ask about a topic."""
        return f"{topic}:{depth}:{type(depth).__name__}"

    @mcp.prompt
    def bare() -> list:
        return ["one", Message("two", role="assistant")]

    @mcp.prompt
    def failing(x: str) -> str:
        raise RuntimeError("no prompt")

    return mcp


class FastMCPConventions(Served):
    build = staticmethod(fastmcp_server)

    def test_initialize(self):
        init = self.client.init
        self.assertEqual(init["serverInfo"]["name"], "compat")
        self.assertEqual(init["serverInfo"]["version"], "9.9.9")
        self.assertEqual(init["instructions"], "hi")
        self.assertIn("logging", init["capabilities"])

    def test_lists_keep_registration_order(self):
        names = [t["name"] for t in self.client.request("tools/list")["tools"]]
        self.assertEqual(names[:4], ["zeta", "add_numbers", "renamed", "titled"])
        uris = [r["uri"] for r in self.client.request("resources/list")["resources"]]
        self.assertEqual(uris, ["res://static", "res://data", "res://bytes", "res://broken", "res://refused"])
        self.assertEqual([p["name"] for p in self.client.request("prompts/list")["prompts"]],
                         ["ask", "bare", "failing"])

    def test_titles(self):
        listed = tools(self.client)
        self.assertEqual(listed["add_numbers"]["title"], "Add Numbers")
        self.assertEqual(listed["renamed"]["title"], "From Annotations")
        self.assertEqual(listed["titled"]["title"], "Given")

    def test_description_is_the_docstring_without_its_sections(self):
        listed = tools(self.client)
        self.assertEqual(listed["zeta"]["description"], "Echo.")
        self.assertEqual(listed["zeta"]["inputSchema"]["properties"]["text"],
                         {"type": "string", "description": "What to echo."})
        self.assertNotIn("description", listed["add_numbers"])

    def test_input_schema(self):
        schema = tools(self.client)["add_numbers"]["inputSchema"]
        self.assertEqual(schema, {
            "type": "object", "additionalProperties": False, "required": ["a"],
            "properties": {"a": {"type": "integer"}, "b": {"type": "integer", "default": 1}}})

    def test_output_schemas(self):
        listed = tools(self.client)
        def schema(name):
            out = dict(listed[name]["outputSchema"])
            out.pop("x-fastmcp-wrap-result", None)
            return out

        self.assertEqual(schema("zeta"), wrapped({"type": "string"}))
        self.assertEqual(schema("add_numbers"), wrapped({"type": "integer"}))
        self.assertEqual(schema("titled"), wrapped({"type": "number"}))
        self.assertEqual(schema("numbers"), wrapped({"type": "array", "items": {"type": "integer"}}))
        self.assertEqual(schema("as_dict"), {"type": "object", "additionalProperties": True})
        self.assertEqual(schema("typed_dict"), {"type": "object", "additionalProperties": {"type": "integer"}})
        self.assertEqual(schema("point")["properties"]["x"], {"type": "integer"})
        self.assertEqual(schema("own_schema"), {"type": "object", "properties": {"n": {"type": "integer"}}})
        for name in ("nothing", "unannotated", "bare_list", "picture", "mixed", "no_schema", "whole", "blocks",
                     "attachment"):
            self.assertNotIn("outputSchema", listed[name], name)

    def test_results(self):
        # `isError` is written when false too, as FastMCP writes it.
        self.assertEqual(self.client.call("zeta", {"text": "hi"}), {
            "content": [{"type": "text", "text": "hi"}], "isError": False, "structuredContent": {"result": "hi"}})
        call = self.ok
        self.assertEqual(call("add_numbers", {"a": 2}), {
            "content": [{"type": "text", "text": "3"}], "structuredContent": {"result": 3}})
        self.assertEqual(call("as_dict"), {
            "content": [{"type": "text", "text": '{"a":1}'}], "structuredContent": {"a": 1}})
        self.assertEqual(call("point", {"p": {"x": 1}}), {
            "content": [{"type": "text", "text": '{"x":2,"y":0}'}], "structuredContent": {"x": 2, "y": 0}})
        self.assertEqual(call("numbers", {"n": 2}), {
            "content": [{"type": "text", "text": "[0,1]"}], "structuredContent": {"result": [0, 1]}})
        self.assertEqual(call("numbers", {"n": 0}), {"content": [], "structuredContent": {"result": []}})
        self.assertEqual(call("nothing"), {"content": []})
        self.assertEqual(call("no_schema"), {"content": [{"type": "text", "text": "3"}]})
        # A dict is structured content even without a schema.
        self.assertEqual(call("unannotated", {"x": 1})["structuredContent"], {"x": 1})
        self.assertEqual(call("bare_list"), {"content": [{"type": "text", "text": '[1,"a"]'}]})
        self.assertEqual(call("picture")["content"], [{"type": "image", "data": "iVBORw==", "mimeType": "image/png"}])
        self.assertEqual([b["type"] for b in call("mixed")["content"]], ["text", "image"])

    def test_arguments_are_converted(self):
        self.assertEqual(self.client.text("add_numbers", {"a": "5", "b": 2.0}), "7")
        self.assertEqual(self.client.text("renamed", {"flag": "true"}), "true")
        self.assertEqual(
            self.client.text("paint", {"color": "red", "when": "2024-05-06", "where": "/tmp/wall", "tags": ["a"]}),
            "RED 2024 wall ['a']")

    def test_bad_arguments_are_tool_errors(self):
        self.assertIn("a", self.error_text("add_numbers", {"a": "five"}))
        self.assertIn("a", self.error_text("add_numbers", {}))
        self.assertIn("extra", self.error_text("add_numbers", {"a": 1, "extra": 2}))
        self.assertIn("color", self.error_text("paint", {"color": "green", "when": "2024-05-06", "where": "x"}))

    def test_arguments_must_be_an_object(self):
        with self.assertRaises(RpcError) as caught:
            self.client.request("tools/call", {"name": "zeta", "arguments": "text"})
        self.assertEqual((caught.exception.code, caught.exception.message), (-32602, "Invalid request parameters"))
        self.assertEqual(caught.exception.data, "")

    def test_error_texts(self):
        self.assertEqual(self.error_text("tool_error"), "as written")
        self.assertEqual(self.error_text("other_error"), "Error calling tool 'other_error': boom")
        self.assertEqual(self.error_text("no_such_tool"), "Unknown tool: 'no_such_tool'")

    def test_mcp_error_from_a_tool_is_the_protocol_error(self):
        with self.assertRaises(RpcError) as caught:
            self.client.call("rpc_error")
        self.assertEqual((caught.exception.code, caught.exception.message), (-32001, "custom"))

    def test_whole_results_and_content_types(self):
        self.assertEqual(self.client.call("whole"), {
            "content": [{"type": "text", "text": "shown"}], "isError": False, "structuredContent": {"n": 1},
            "_meta": {"k": "v"}})
        self.assertEqual(self.client.call("blocks")["content"], [
            {"type": "text", "text": "a"}, {"type": "image", "data": "eA==", "mimeType": "image/png"}])
        embedded = self.client.call("attachment")["content"][0]
        self.assertEqual(embedded["type"], "resource")
        self.assertEqual(embedded["resource"]["text"], "a,b")

    def test_logging_and_progress(self):
        client = self.running.client().listen()
        client.request("logging/setLevel", {"level": "debug"})
        result = client.call("logs", meta={"progressToken": "t"})
        self.assertEqual(result["content"][0]["text"], "str 1")
        messages = log_messages(client, 2)
        self.assertEqual(messages[0], {"level": "info", "data": {"msg": "hello", "extra": {"k": 1}}})
        self.assertEqual(messages[1], {"level": "warning", "logger": "app", "data": {"msg": "careful", "extra": None}})
        progress = client.wait_for("notifications/progress")["params"]
        self.assertEqual((progress["progress"], progress["total"], progress["message"]), (1, 2, "half"))

    def test_context_reads_resources(self):
        self.assertEqual(self.client.text("reads"), "static text")

    def test_resources(self):
        listed = {r["uri"]: r for r in self.client.request("resources/list")["resources"]}
        self.assertEqual(listed["res://static"],
                         {"uri": "res://static", "name": "static", "description": "Static text.", "mimeType": "text/plain"})
        self.assertNotIn("description", listed["res://data"])
        read = lambda uri: self.client.request("resources/read", {"uri": uri})["contents"][0]  # noqa: E731
        self.assertEqual(read("res://static"), {"uri": "res://static", "mimeType": "text/plain", "text": "static text"})
        self.assertEqual(json.loads(read("res://data")["text"]), {"a": [1, 2]})
        self.assertEqual(read("res://data")["mimeType"], "text/plain")
        self.assertEqual(read("res://bytes")["blob"], "AAE=")
        self.assertEqual(json.loads(read("item://a%20b/7")["text"]), {"kind": "a b", "ident": 7})

    def test_resource_errors(self):
        def failure(uri):
            with self.assertRaises(RpcError) as caught:
                self.client.request("resources/read", {"uri": uri})
            return caught.exception.code, caught.exception.message

        self.assertEqual(failure("res://broken"), (-32603, "Error reading resource 'res://broken': bad read"))
        self.assertEqual(failure("res://refused"), (-32603, "refused as written"))
        self.assertEqual(failure("item://a/seven"), (-32602, "Invalid int value for ident: 'seven'"))
        # FastMCP 4.2's words for a URI nothing serves; `data` is the engine's.
        with self.assertRaises(RpcError) as caught:
            self.client.request("resources/read", {"uri": "res://none"})
        self.assertEqual((caught.exception.code, caught.exception.message, caught.exception.data),
                         (-32602, "Resource not found: 'res://none'", {"uri": "res://none"}))
        self.assertEqual(failure("res://it's"), (-32602, "Resource not found: \"res://it's\""))

    def test_prompts(self):
        listed = {p["name"]: p for p in self.client.request("prompts/list")["prompts"]}
        self.assertEqual(listed["ask"]["description"], "Ask about a topic.")
        topic, depth = listed["ask"]["arguments"]
        self.assertEqual(topic, {"name": "topic", "required": True})
        self.assertEqual(depth["required"], False)
        self.assertIn('{"type":"integer"}', depth["description"])
        got = self.client.request("prompts/get", {"name": "ask", "arguments": {"topic": "t", "depth": "3"}})
        self.assertEqual(got["messages"], [{"role": "user", "content": {"type": "text", "text": "t:3:int"}}])
        self.assertEqual(got["description"], "Ask about a topic.")
        got = self.client.request("prompts/get", {"name": "bare"})
        self.assertEqual([m["role"] for m in got["messages"]], ["user", "assistant"])
        self.assertNotIn("description", got)

    def test_prompt_errors(self):
        def failure(name, arguments):
            with self.assertRaises(RpcError) as caught:
                self.client.request("prompts/get", {"name": name, "arguments": arguments})
            return caught.exception.code, caught.exception.message

        self.assertEqual(failure("failing", {"x": "1"}), (-32603, "Error rendering prompt 'failing': no prompt"))
        # As FastMCP 4.2 words them: the name quoted, the missing names as a set, no `data`.
        self.assertEqual(failure("nope", {}), (-32602, "Unknown prompt: 'nope'"))
        with self.assertRaises(RpcError) as caught:
            self.client.request("prompts/get", {"name": "ask", "arguments": {}})
        self.assertEqual((caught.exception.code, caught.exception.message, caught.exception.data),
                         (-32602, "Missing required arguments: {'topic'}", None))
        code, message = failure("ask", {"topic": "t", "depth": "deep"})
        self.assertEqual(code, -32602)
        self.assertTrue(message.startswith("Could not convert argument 'depth' with value 'deep'"), message)
        self.assertEqual(failure("ask", {})[0], -32602)


def sdk_server(cls=MCPServer):
    mcp = cls("sdk")

    @mcp.tool()
    def zeta(text: str) -> str:
        """Echo.

        Args:
            text: What to echo.
        """
        return text

    @mcp.tool()
    def add(a: int, b: int = 1) -> int:
        return a + b

    @mcp.tool()
    def loose(x, items: list[int] = []) -> dict[str, typing.Any]:  # noqa: B006
        return {"x": x, "items": items}

    @mcp.tool()
    def bare() -> dict:
        return {"a": 1}

    @mcp.tool()
    def nothing() -> None:
        return None

    @mcp.tool()
    def several() -> list[str]:
        return ["a", "b"]

    @mcp.tool(structured_output=False)
    def unstructured() -> int:
        return 3

    @mcp.tool()
    def tool_error() -> str:
        raise ToolError("as written")

    @mcp.tool()
    def other_error() -> str:
        raise ValueError("boom")

    @mcp.tool()
    async def logs(ctx: SContext) -> str:
        await ctx.info("hello")
        await ctx.log("warning", "careful", logger_name="app")
        return "ok"

    @mcp.resource("res://static")
    def static() -> str:
        return "static text"

    @mcp.resource("res://broken")
    def broken() -> str:
        raise ValueError("bad read")

    @mcp.prompt()
    def ask(topic: str) -> str:
        return topic

    @mcp.prompt()
    def failing(x: str) -> str:
        raise RuntimeError("no prompt")

    return mcp


class SDKConventions(Served):
    build = staticmethod(sdk_server)

    def test_refusals_in_the_words_of_the_sdk(self):
        def failure(method, params):
            with self.assertRaises(RpcError) as caught:
                self.client.request(method, params)
            return caught.exception.code, caught.exception.message, caught.exception.data

        # Measured with mcp 2.x: bare names, the missing arguments as a set, `data` only for the URI.
        self.assertEqual(failure("resources/read", {"uri": "res://none"}),
                         (-32602, "Unknown resource: res://none", {"uri": "res://none"}))
        self.assertEqual(failure("prompts/get", {"name": "nope", "arguments": {}}),
                         (-32602, "Unknown prompt: nope", None))
        self.assertEqual(failure("prompts/get", {"name": "ask", "arguments": {}}),
                         (-32602, "Missing required arguments: {'topic'}", None))
        self.assertEqual(failure("tools/call", {"name": "zeta", "arguments": [1]}),
                         (-32602, "Invalid request parameters", ""))

    def test_initialize(self):
        self.assertEqual(self.client.init["serverInfo"]["version"], "")

    def test_tool_definitions(self):
        listed = tools(self.client)
        self.assertNotIn("title", listed["zeta"])
        self.assertEqual(listed["add"]["description"], "")
        self.assertTrue(listed["zeta"]["description"].startswith("Echo.\n\n"))
        self.assertIn("Args:", listed["zeta"]["description"])
        self.assertEqual(listed["loose"]["inputSchema"]["properties"]["x"], {"type": "string"})
        self.assertEqual(listed["zeta"]["outputSchema"], wrapped({"type": "string"}))
        self.assertEqual(listed["nothing"]["outputSchema"], wrapped({"type": "null"}))
        self.assertEqual(listed["loose"]["outputSchema"], {"type": "object", "additionalProperties": True})
        self.assertNotIn("outputSchema", listed["bare"])
        self.assertNotIn("outputSchema", listed["unstructured"])

    def test_results(self):
        # `isError` is written when false too, as the SDK writes it.
        self.assertEqual(self.client.call("add", {"a": 2}), {
            "content": [{"type": "text", "text": "3"}], "isError": False, "structuredContent": {"result": 3}})
        call = self.ok
        self.assertEqual(call("bare"), {"content": [{"type": "text", "text": '{"a":1}'}]})
        self.assertEqual(call("nothing"), {"content": [], "structuredContent": {"result": None}})
        self.assertEqual(call("several"), {
            "content": [{"type": "text", "text": "a"}, {"type": "text", "text": "b"}],
            "structuredContent": {"result": ["a", "b"]}})
        self.assertEqual(call("unstructured"), {"content": [{"type": "text", "text": "3"}]})

    def test_arguments(self):
        # Undeclared arguments are dropped; JSON in a string is decoded for a parameter that is not text.
        self.assertEqual(self.client.text("add", {"a": "5", "junk": 1}), "6")
        result = self.client.call("loose", {"x": "[1]", "items": "[1, 2]"})
        self.assertEqual(result["structuredContent"], {"x": "[1]", "items": [1, 2]})
        self.assertTrue(self.error_text("add", {"a": "five"}).startswith("Error executing tool add: "))

    def test_error_texts(self):
        self.assertEqual(self.error_text("tool_error"), "Error executing tool tool_error: as written")
        self.assertEqual(self.error_text("other_error"), "Error executing tool other_error")
        self.assertEqual(self.error_text("no_such_tool"), "Unknown tool: no_such_tool")

    def test_logging_data_is_the_message(self):
        client = self.running.client().listen()
        client.request("logging/setLevel", {"level": "debug"})
        client.call("logs")
        messages = log_messages(client, 2)
        self.assertEqual(messages, [{"level": "info", "data": "hello"},
                                    {"level": "warning", "logger": "app", "data": "careful"}])

    def test_resources_and_prompts(self):
        listed = self.client.request("resources/list")["resources"][0]
        self.assertEqual((listed["mimeType"], listed["description"]), ("text/plain", ""))
        with self.assertRaises(RpcError) as caught:
            self.client.request("resources/read", {"uri": "res://broken"})
        self.assertEqual((caught.exception.code, caught.exception.message, caught.exception.data),
                         (-32603, "Error reading resource res://broken", {"uri": "res://broken"}))
        got = self.client.request("prompts/get", {"name": "ask", "arguments": {"topic": "t"}})
        self.assertEqual(got["description"], "")
        with self.assertRaises(RpcError) as caught:
            self.client.request("prompts/get", {"name": "failing", "arguments": {"x": "1"}})
        self.assertEqual((caught.exception.code, caught.exception.message), (-32603, "Internal server error"))


def tools_only_server():
    mcp = MCPServer("tools-only")

    @mcp.tool()
    def one() -> int:
        return 1

    return mcp


class SDKEmptyLists(Served):
    """mcp 2.x advertises and lists resources and prompts a server does not have."""

    build = staticmethod(tools_only_server)

    def test_capabilities_and_empty_lists(self):
        capabilities = self.client.init["capabilities"]
        self.assertIn("resources", capabilities)
        self.assertIn("prompts", capabilities)
        self.assertEqual(self.client.request("resources/list")["resources"], [])
        self.assertEqual(self.client.request("resources/templates/list")["resourceTemplates"], [])
        self.assertEqual(self.client.request("prompts/list")["prompts"], [])
        with self.assertRaises(RpcError) as caught:
            self.client.request("prompts/get", {"name": "none"})
        self.assertEqual(caught.exception.code, -32602)


MIDDLEWARE_SEEN = []


def middleware_server():
    from tower_mcp.mcpserver.context import CallNext, HandlerResult, ServerRequestContext
    from tower_mcp.mcpserver.exceptions import MCPError
    from tower_mcp.types import INVALID_PARAMS, ToolAnnotations

    seen = MIDDLEWARE_SEEN

    async def reject(ctx: ServerRequestContext[typing.Any, typing.Any], call_next: CallNext) -> HandlerResult:
        seen.append((ctx.method, ctx.params))
        if ctx.method == "tools/call" and ctx.params is not None:
            name = ctx.params.get("name")
            if name not in {tool.name for tool in await mcp.list_tools()}:
                raise MCPError(code=INVALID_PARAMS, message=f"Unknown tool: {name}")
            if (ctx.params.get("arguments") or {}).get("a") == 13:
                raise MCPError(code=INVALID_PARAMS, message="unlucky")
        if ctx.method == "prompts/get" and "topic" not in (ctx.params.get("arguments") or {}):
            raise MCPError(code=INVALID_PARAMS, message="topic is required")
        return await call_next(ctx)

    mcp = MCPServer("mw", middleware=[reject], subscriptions=False)

    @mcp.tool(annotations=ToolAnnotations(read_only_hint=True, open_world_hint=False))
    def double(a: int) -> int:
        return a * 2

    @mcp.tool()
    async def later(a: int) -> str:
        return str(a)

    @mcp.tool(name="renamed")
    def original_name(a: int) -> int:
        return a

    @mcp.prompt()
    def ask(topic: str) -> str:
        return f"Tell me about {topic}"

    return mcp


class SDKMiddleware(Served):
    build = staticmethod(middleware_server)

    def test_calls_pass_through_the_middleware(self):
        self.assertEqual(self.client.call("double", {"a": 4})["structuredContent"], {"result": 8})
        self.assertEqual(self.client.text("later", {"a": 4}), "4")
        self.assertIn(("tools/call", {"name": "double", "arguments": {"a": 4}}), MIDDLEWARE_SEEN)
        with self.assertRaises(RpcError) as caught:
            self.client.call("double", {"a": 13})
        self.assertEqual((caught.exception.code, caught.exception.message), (-32602, "unlucky"))
        self.assertTrue(self.error_text("double", {"a": "x"}).startswith("Error executing tool double: "))

    def test_unknown_tool_is_the_rpc_error_the_middleware_raises(self):
        with self.assertRaises(RpcError) as caught:
            self.client.call("nope")
        self.assertEqual((caught.exception.code, caught.exception.message), (-32602, "Unknown tool: nope"))

    def test_prompts(self):
        got = self.client.request("prompts/get", {"name": "ask", "arguments": {"topic": "t"}})
        self.assertEqual(got["messages"][0]["content"]["text"], "Tell me about t")

    @unittest.skipIf(pydantic is None, "pydantic is not installed")
    def test_argument_model_is_named_after_the_function(self):
        self.assertTrue(self.error_text("renamed", {"a": "x"}).startswith(
            "Error executing tool renamed: 1 validation error for original_nameArguments\n"))

    def test_snake_case_annotations(self):
        self.assertEqual(tools(self.client)["double"]["annotations"], {"readOnlyHint": True, "openWorldHint": False})


class SDK1Conventions(Served):
    build = staticmethod(lambda: sdk_server(SDK1))

    def test_experimental_capability(self):
        self.assertEqual(self.client.init["capabilities"]["experimental"], {})

    def test_errors_are_not_masked_and_have_code_zero(self):
        self.assertEqual(self.error_text("other_error"), "Error executing tool other_error: boom")
        for method, params, message in (
                ("resources/read", {"uri": "res://broken"}, "Error reading resource res://broken: bad read"),
                ("prompts/get", {"name": "failing", "arguments": {"x": "1"}},
                 "Error rendering prompt failing: no prompt")):
            with self.assertRaises(RpcError) as caught:
                self.client.request(method, params)
            self.assertEqual((caught.exception.code, caught.exception.message), (0, message))
        with self.assertRaises(RpcError) as caught:
            self.client.request("resources/read", {"uri": "res://none"})
        self.assertEqual(caught.exception.code, 0)


def plain_server():
    server = Server("plain", output_schemas=True, coerce_arguments=True)

    @server.tool
    def add(a: int, b: int = 1) -> int:
        "Add."
        return a + b

    @server.tool
    def point(p: Point) -> Point:
        return Point(p.x, p.y + 1)

    @server.tool
    def text(s: str) -> str:
        return s

    @server.tool
    async def with_context(n: int, ctx: Context) -> list[int]:
        return [n, n]

    return server


class OptIn(Served):
    """`Server(output_schemas=True, coerce_arguments=True)` keeps the plain conventions otherwise."""

    build = staticmethod(plain_server)

    def test_definitions(self):
        listed = tools(self.client)
        self.assertEqual(sorted(listed), ["add", "point", "text", "with_context"])
        self.assertNotIn("title", listed["add"])
        self.assertEqual(listed["add"]["outputSchema"], wrapped({"type": "integer"}))
        self.assertEqual(listed["point"]["outputSchema"]["type"], "object")
        self.assertNotIn("ctx", listed["with_context"]["inputSchema"]["properties"])

    def test_calls(self):
        self.assertEqual(self.client.call("add", {"a": "4"}), {
            "content": [{"type": "text", "text": "5"}], "structuredContent": {"result": 5}})
        self.assertEqual(self.client.call("point", {"p": {"x": 1}})["structuredContent"], {"x": 1, "y": 1})
        self.assertEqual(self.client.call("text", {"s": "x"}), {
            "content": [{"type": "text", "text": "x"}], "structuredContent": {"result": "x"}})
        self.assertEqual(self.client.call("with_context", {"n": 2})["structuredContent"], {"result": [2, 2]})
        self.assertTrue(self.client.call("add", {"a": 1, "zzz": 1}).get("isError"))

    def test_unknown_tool_stays_a_protocol_error(self):
        with self.assertRaises(RpcError) as caught:
            self.client.call("nope")
        self.assertEqual(caught.exception.code, -32602)

    def test_the_default_server_is_unchanged(self):
        server = Server("default")

        @server.tool
        def add(a: int) -> int:
            return a

        spec = server._tools[0][0]
        self.assertIsNone(spec.get("outputSchema"))
        self.assertIsNone(server._conv)


class Auth(unittest.TestCase):
    def test_context_auth(self):
        server = Server("auth")

        @server.tool
        def who(ctx: Context) -> str:
            identity = ctx.auth
            return "nobody" if identity is None else f"{identity['subject']} {sorted(identity['scopes'])}"

        running = Running(server, auth={"type": "bearer", "tokens": [
            {"token": "s3cret-token-for-tests", "subject": "alice", "scopes": ["read", "write"]}]})
        try:
            import http.client
            body = {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": {"name": "who", "arguments": {}, "_meta": {
                        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                        "io.modelcontextprotocol/clientCapabilities": {},
                        "io.modelcontextprotocol/clientInfo": {"name": "t", "version": "1"}}}}
            headers = {"Content-Type": "application/json", "Accept": "application/json, text/event-stream",
                       "MCP-Protocol-Version": "2026-07-28", "Mcp-Method": "tools/call", "Mcp-Name": "who"}

            def post(extra):
                conn = http.client.HTTPConnection("127.0.0.1", running.port, timeout=10)
                conn.request("POST", "/mcp", json.dumps(body), {**headers, **extra})
                response = conn.getresponse()
                data = response.read().decode()
                conn.close()
                return response.status, data

            status, _ = post({})
            self.assertEqual(status, 401)
            status, data = post({"Authorization": "Bearer s3cret-token-for-tests"})
            self.assertEqual(status, 200, data)
            self.assertIn("alice ['read', 'write']", data)
        finally:
            running.stop()

    def test_context_auth_is_none_without_authentication(self):
        server = Server("open")

        @server.tool
        def who(ctx: Context) -> str:
            return repr(ctx.auth)

        running = Running(server)
        try:
            self.assertEqual(running.client().text("who"), "None")
        finally:
            running.stop()


STDIO_SERVER = """
import contextlib, sys
from tower_mcp.fastmcp import FastMCP, Context

@contextlib.asynccontextmanager
async def lifespan(server):
    print("lifespan up", file=sys.stderr, flush=True)
    yield {"db": "connected"}
    print("lifespan down", file=sys.stderr, flush=True)

mcp = FastMCP("parent", lifespan=lifespan, mask_error_details=True)
child = FastMCP("child")

@child.tool
def hello() -> str:
    return "from the child"

@child.resource("data://item")
def item() -> str:
    return "child item"

def state(ctx: Context) -> str:
    return ctx.lifespan_context["db"] + " " + ctx.request_context.lifespan_context["db"]

@mcp.tool
def secret() -> str:
    raise RuntimeError("internal detail")

mcp.tool(state, name="db_state")
mcp.add_tool(hello)
mcp.mount(child, namespace="kid")
mcp.run()
"""


class OverStdio(unittest.TestCase):
    """`run()` of the framework classes: stdio by default, lifespan, mounted servers."""

    def test_lifespan_mount_and_masked_errors(self):
        process = subprocess.Popen([sys.executable, "-c", STDIO_SERVER], stdin=subprocess.PIPE,
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        try:
            def rpc(ident, method, params=None):
                process.stdin.write(json.dumps({"jsonrpc": "2.0", "id": ident, "method": method,
                                                "params": params or {}}) + "\n")
                process.stdin.flush()
                while True:
                    message = json.loads(process.stdout.readline())
                    if message.get("id") == ident:
                        return message

            rpc(1, "initialize", {"protocolVersion": "2025-11-25", "capabilities": {},
                                  "clientInfo": {"name": "t", "version": "1"}})
            process.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}) + "\n")
            names = [t["name"] for t in rpc(2, "tools/list")["result"]["tools"]]
            self.assertEqual(names, ["secret", "db_state", "hello", "kid_hello"])
            text = lambda r: r["result"]["content"][0]["text"]  # noqa: E731
            self.assertEqual(text(rpc(3, "tools/call", {"name": "db_state", "arguments": {}})),
                             "connected connected")
            self.assertEqual(text(rpc(4, "tools/call", {"name": "kid_hello", "arguments": {}})), "from the child")
            masked = rpc(5, "tools/call", {"name": "secret", "arguments": {}})["result"]
            self.assertEqual((masked["isError"], masked["content"][0]["text"]), (True, "Error calling tool 'secret'"))
            read = rpc(6, "resources/read", {"uri": "data://kid/item"})["result"]["contents"][0]
            self.assertEqual(read["text"], "child item")
        finally:
            process.stdin.close()
            process.wait(5)
            errors = process.stderr.read()
            process.stdout.close()
            process.stderr.close()
        self.assertIn("lifespan up", errors)
        self.assertIn("lifespan down", errors)


class Imports(unittest.TestCase):
    def run_python(self, code):
        return subprocess.run([sys.executable, "-c", code], capture_output=True, text=True, check=True).stdout.strip()

    def test_import_stays_light(self):
        heavy = "['asyncio', 'typing', 'inspect', 'json', 'pydantic', 'tower_mcp._compat', 'tower_mcp._frameworks']"
        out = self.run_python(f"import sys, tower_mcp; print([m for m in {heavy} if m in sys.modules])")
        self.assertEqual(out, "[]")

    def test_framework_modules_do_not_import_pydantic(self):
        heavy = "['asyncio', 'typing', 'inspect', 'json', 'pydantic']"
        code = ("import sys, tower_mcp.fastmcp, tower_mcp.mcpserver\n"
                "from tower_mcp.fastmcp import FastMCP\n"
                "mcp = FastMCP('x')\n"
                "@mcp.tool\n"
                "def echo(text: str) -> str:\n"
                "    return text\n"
                f"print([m for m in {heavy} if m in sys.modules])")
        self.assertEqual(self.run_python(code), "[]")

    def test_names_on_the_package(self):
        import tower_mcp
        self.assertIs(tower_mcp.FastMCP, FastMCP)
        self.assertIs(tower_mcp.MCPServer, MCPServer)
        self.assertTrue(issubclass(FastMCP, Server))


def f_scalars(a: int, b: float, c: str, d: bool, e: bytes = b"x"): ...
def f_defaults(a: int = 3, b: str = "x", c: typing.Optional[int] = None, d: float = 1.5, e: bool = False): ...
def f_optional(a: typing.Optional[str], b: typing.Union[int, str], c: int | None = None): ...
def f_containers(a: list, b: list[int], c: dict, d: dict[str, int], e: tuple[int, str], f: set[str],
                 g: tuple[int, ...], h: dict[str, typing.Any], i: list[list[float]]): ...
def f_literal(a: typing.Literal["x", "y"], b: typing.Literal[1, 2] = 1, c: typing.Literal["only"] = "only"): ...
def f_enum(a: Color, b: Color = Color.RED, c: typing.Optional[Color] = None): ...
def f_dates(a: datetime.datetime, b: datetime.date, c: datetime.time, d: datetime.timedelta): ...
def f_misc(a: pathlib.Path, b: uuid.UUID, c: decimal.Decimal, d: typing.Any, e=None, f=5): ...
def f_dataclass(a: Point, b: list[Point], c: typing.Optional[Point] = None): ...
def f_typed_dict(a: Movie, b: list[Movie]): ...


SIGNATURES = [f_scalars, f_defaults, f_optional, f_containers, f_literal, f_enum, f_dates, f_misc,
              f_dataclass, f_typed_dict]
RETURNS = [int, str, float, bool, bytes, list[int], dict[str, int], dict, Point, Movie, typing.Optional[int],
           typing.Union[int, str], Color, datetime.datetime, datetime.date, tuple[int, str], set[int],
           list[Point], typing.Literal["a", "b"], decimal.Decimal, uuid.UUID, pathlib.Path, dict[str, Point]]


@unittest.skipIf(pydantic is None, "pydantic is not installed")
class AgainstPydantic(unittest.TestCase):
    """Without pydantic the package makes schemas and converts arguments
    itself. Both must agree with what pydantic does for the same types."""

    def setUp(self):
        sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "..", "ports", "replay"))
        try:
            import compare
            self.normal = lambda schema: compare.normalise_schema(schema) if hasattr(compare, "normalise_schema") \
                else schema
        except ImportError:
            self.normal = lambda schema: schema

    def both(self, make):
        with_pydantic = make()
        saved = sys.modules.pop("pydantic")
        try:
            own = make()
        finally:
            sys.modules["pydantic"] = saved
        return own, with_pydantic

    def test_input_schemas(self):
        conv = _compat.FastMCPConventions()
        for fn in SIGNATURES:
            own, theirs = self.both(lambda: _compat.Arguments(fn, (), conv).schema)
            self.assertEqual(json.loads(json.dumps(own, sort_keys=True)),
                             json.loads(json.dumps(theirs, sort_keys=True)), fn.__name__)

    def test_output_schemas(self):
        for conv in (_compat.FastMCPConventions(), _compat.SDKConventions()):
            for tp in RETURNS:
                if tp is Movie and sys.version_info < (3, 12):
                    # pydantic refuses `typing.TypedDict` before Python 3.12 (it wants
                    # typing_extensions'), so there is nothing to agree with here.
                    continue
                own, theirs = self.both(lambda: conv.output(tp))
                # The SDK keeps pydantic's generated titles and its `$defs`; the
                # standard-library path writes the same schema inline, untitled.
                self.assertEqual(own[1], theirs[1], f"{conv.name} {tp}")
                self.assertEqual(_compat.tidy(own[0]) if own[0] else None,
                                 _compat.tidy(theirs[0]) if theirs[0] else None, f"{conv.name} {tp}")

    def test_validation(self):
        conv = _compat.FastMCPConventions()
        cases = [
            (f_scalars, {"a": "5", "b": 2, "c": "s", "d": "yes"}, True),
            (f_scalars, {"a": 1.0, "b": "2.5", "c": "s", "d": 1}, True),
            (f_scalars, {"a": 1.5, "b": 2, "c": "s", "d": True}, False),
            (f_scalars, {"a": 1, "b": 2, "c": 3, "d": True}, False),
            (f_scalars, {"a": 1, "b": 2, "c": "s"}, False),
            (f_scalars, {"a": 1, "b": 2, "c": "s", "d": True, "zzz": 1}, False),
            (f_defaults, {}, True),
            (f_defaults, {"c": "7"}, True),
            (f_optional, {"a": None, "b": "x"}, True),
            (f_optional, {"a": None, "b": 3, "c": "4"}, True),
            (f_optional, {"a": 3, "b": 3}, False),
            (f_containers, {"a": [1], "b": ["1", 2], "c": {}, "d": {"k": "1"}, "e": [1, "x"], "f": ["a", "a"],
                            "g": [1, 2], "h": {"x": None}, "i": [[1, "2"]]}, True),
            (f_containers, {"a": "[1]", "b": [1], "c": {}, "d": {}, "e": [1, "x"], "f": [], "g": [], "h": {},
                            "i": []}, False),
            (f_literal, {"a": "x"}, True),
            (f_literal, {"a": "z"}, False),
            (f_enum, {"a": "red"}, True),
            (f_enum, {"a": "green"}, False),
            (f_dates, {"a": "2024-01-02T03:04:05Z", "b": "2024-01-02", "c": "03:04:05", "d": 3}, None),
            (f_misc, {"a": "/tmp/x", "b": "12345678-1234-5678-1234-567812345678", "c": "1.50", "d": [1]}, True),
            (f_misc, {"a": "/tmp/x", "b": "nope", "c": "1.50", "d": 1}, False),
            (f_dataclass, {"a": {"x": "1"}, "b": [{"x": 1, "y": 2}]}, True),
            (f_dataclass, {"a": {"y": 1}, "b": []}, False),
            (f_typed_dict, {"a": {"title": "t", "year": "1999"}, "b": []}, True),
            (f_typed_dict, {"a": {"title": "t"}, "b": []}, False),
        ]
        for fn, arguments, accepted in cases:
            own, theirs = self.both(lambda: _compat.Arguments(fn, (), conv))
            outcomes = []
            for arguments_for in (own, theirs):
                try:
                    outcomes.append(arguments_for.validate(json.loads(json.dumps(arguments))))
                except Exception as error:
                    outcomes.append(type(error))
            if accepted is None:  # timedelta from a number is beyond the standard-library path
                continue
            ok = [not isinstance(o, type) for o in outcomes]
            self.assertEqual(ok, [accepted, accepted], f"{fn.__name__} {arguments} {outcomes}")
            if accepted:
                # pydantic fills in defaults; the standard-library path leaves them to the call.
                defaults = {name: p.default for name, p in inspect.signature(fn).parameters.items()
                            if p.default is not inspect.Parameter.empty}
                self.assertEqual({**defaults, **outcomes[0]}, outcomes[1], f"{fn.__name__} {arguments}")

    def test_results_serialise_alike(self):
        conv = _compat.FastMCPConventions()
        values = [1, 1.5, "s", True, None, [1, "a"], {"a": [1]}, Point(1, 2), Color.RED,
                  datetime.date(2024, 1, 2), datetime.datetime(2024, 1, 2, 3, 4, 5), decimal.Decimal("1.50"),
                  uuid.UUID(int=5), pathlib.PurePosixPath("/a/b"), (1, 2), {"k": Point(1, 2)},
                  datetime.datetime(2024, 1, 2, tzinfo=datetime.timezone.utc)]
        saved = sys.modules.get("pydantic_core")
        for value in values:
            for mode in (0, 1 if isinstance(value, (dict, Point)) else 2):
                theirs = conv.result(value, mode)
                sys.modules.pop("pydantic_core")
                try:
                    own = conv.result(value, mode)
                finally:
                    sys.modules["pydantic_core"] = saved
                self.assertEqual(own, theirs, repr(value))


class Docstrings(unittest.TestCase):
    def test_google(self):
        def fn(a, b):
            """Summary line.

            More text.

            Args:
                a: First.
                b (int): Second,
                    continued.

            Returns:
                Something.

            Raises:
                ValueError: Sometimes.
            """
        self.assertEqual(_compat.parse_doc(fn), ("Summary line.\n\nMore text.", {"a": "First.", "b": "Second,\ncontinued."}))

    def test_numpy(self):
        def fn(a, b):
            """Summary.

            Parameters
            ----------
            a : int
                First.
            b : str
                Second.

            Returns
            -------
            int
            """
        self.assertEqual(_compat.parse_doc(fn), ("Summary.", {"a": "First.", "b": "Second."}))

    def test_sphinx(self):
        def fn(a):
            """Summary.

            :param a: First.
            :returns: Something.
            """
        self.assertEqual(_compat.parse_doc(fn), ("Summary.", {"a": "First."}))

    def test_plain(self):
        def fn(a):
            """Just text
            over two lines."""
        self.assertEqual(_compat.parse_doc(fn), ("Just text\nover two lines.", {}))

        def none(a): ...
        self.assertEqual(_compat.parse_doc(none), (None, {}))


class SDKInternals(unittest.TestCase):
    """What servers written for mcp 2.x reach into, and decorators around tools."""

    def test_wrapped_function_keeps_its_parameters(self):
        import functools
        server = MCPServer("wrapped")

        def logged(fn):
            @functools.wraps(fn)
            def wrapper(*args, **kwargs):
                return fn(*args, **kwargs)
            return wrapper

        @server.tool()
        @logged
        def add(a: int, b: int = 2) -> int:
            return a + b

        spec, handler, _ = server._tools[0]
        self.assertEqual(sorted(spec["inputSchema"]["properties"]), ["a", "b"])
        self.assertEqual(spec["inputSchema"]["required"], ["a"])
        self.assertEqual(handler[0]({"a": "3"}).value["structuredContent"], {"result": 5})

    def test_tool_manager_argument_model_and_schemas(self):
        try:
            import pydantic
        except ImportError:
            self.skipTest("needs pydantic, as the servers that do this have it")
        server = MCPServer("managed")

        @server.tool()
        def scale(value: float, factor: int = 2, **extra) -> str:
            return f"{value * factor} {sorted(extra)}"

        tool = server._tool_manager.get_tool("scale")
        self.assertIsNone(server._tool_manager.get_tool("missing"))
        self.assertIs(tool, server._tool_manager.get_tool("scale"))
        model = tool.fn_metadata.arg_model
        self.assertEqual(model.__name__, "scaleArguments")
        self.assertEqual(model.model_validate({"value": "1.5"}).model_dump_one_level(), {"value": 1.5, "factor": 2})

        class Strict(model):
            model_config = pydantic.ConfigDict(extra="forbid")

        tool.fn_metadata.arg_model = Strict
        tool.parameters["properties"]["value"]["description"] = "edited"
        call = server._tools[0][1][0]
        self.assertEqual(call({"value": 2, "factor": "3"}), "6.0 []")
        with self.assertRaises(ToolError):
            call({"value": 2, "other": 1})   # the replaced model rejects what the default one drops
        self.assertEqual(server._tools[0][0]["inputSchema"]["properties"]["value"]["description"], "edited")

    def test_resource_contents_by_keyword(self):
        from tower_mcp.types import BlobResourceContents, CallToolResult, EmbeddedResource
        result = CallToolResult(content=[EmbeddedResource(type="resource", resource=BlobResourceContents(
            uri="x://y", mime_type="application/zip", blob="AAAA"))])
        self.assertEqual(result._tool_result()["content"], [{"type": "resource", "resource": {
            "uri": "x://y", "mimeType": "application/zip", "blob": "AAAA"}}])

    def test_required_field_after_optional_field(self):
        try:
            from pydantic import Field
        except ImportError:
            self.skipTest("needs pydantic")
        server = MCPServer("fields")

        @server.tool()
        def find(section: typing.Optional[str] = Field(default=None, description="Where"),
                 query: str = Field(description="What"),
                 limit: int = Field(default=20, ge=1, le=100)) -> str:
            return f"{section} {query} {limit}"

        spec, handler, _ = server._tools[0]
        self.assertEqual(spec["inputSchema"]["required"], ["query"])
        self.assertEqual(spec["inputSchema"]["properties"]["limit"]["maximum"], 100)
        self.assertEqual(handler[0]({"query": "q"}), "None q 20")
        with self.assertRaises(ToolError):
            handler[0]({})

    def test_content_block_model_dump(self):
        image = ImageContent(type="image", data="AAAA", mimeType="image/png")
        self.assertEqual(image.model_dump(by_alias=True, exclude_none=True),
                         {"type": "image", "data": "AAAA", "mimeType": "image/png"})
        self.assertEqual(image.model_dump(by_alias=False)["mime_type"], "image/png")
        snake = ImageContent(type="image", data="AAAA", mime_type="image/png")
        self.assertEqual((snake.mime_type, snake._content()), ("image/png", image._content()))

    def test_run_keeps_engine_http_options(self):
        server = MCPServer("auth")
        auth = {"type": "bearer", "tokens": ["t"]}
        http = server._options_for("http", {"host": "127.0.0.1", "port": 1, "auth": auth, "allowed_hosts": ["h"]})
        self.assertEqual(http["auth"], auth)
        self.assertEqual(http["allowed_hosts"], ["h"])


def _has_pydantic():
    try:
        import pydantic  # noqa: F401
        return True
    except ImportError:
        return False


def sdk_subclass_server():
    """A server that reaches below the decorators the way mcp 2.x servers do:
    overridden methods, extensions, a low-level handler, its own `Tool`."""
    from tower_mcp.mcpserver.exceptions import ToolError as SDKToolError, UnexpectedToolError
    from tower_mcp.mcpserver.extension import Extension
    from tower_mcp.mcpserver.tools.base import Tool
    from tower_mcp.mcpserver.utilities.func_metadata import func_metadata
    from tower_mcp.types import Annotations, CallToolResult, EmptyResult, SubscribeRequestParams

    class Stamp(Extension):
        identifier = "io.example/stamp"

        def settings(self):
            return {"key": "stamped"}

        async def intercept_tool_call(self, params, ctx, call_next):
            result = await call_next(ctx)
            if params.name != "double" or result.is_error:
                return result
            return CallToolResult(content=result.content, structured_content=result.structured_content,
                                  meta={"stamped": params.name, "asked": (params.meta or {}).get("ask")})

    class Sorted(MCPServer):
        async def list_tools(self, *args, **kwargs):
            return sorted(await super().list_tools(*args, **kwargs), key=lambda tool: tool.name)

        async def call_tool(self, name, arguments, context=None):
            try:
                return await super().call_tool(name, arguments, context)
            except UnexpectedToolError as exc:
                raise SDKToolError(f"{exc}: {exc.__cause__}") from exc.__cause__

        async def read_resource(self, uri, context=None):
            SUBCLASS_SEEN.append(("read", str(uri)))
            return await super().read_resource(uri, context)

        async def get_prompt(self, name, arguments=None, context=None):
            SUBCLASS_SEEN.append(("prompt", name))
            return await super().get_prompt(name, arguments, context)

    mcp = Sorted("subclassed", extensions=[Stamp()])

    @mcp.tool()
    def zeta() -> str:
        raise ValueError("the reason")

    @mcp.tool()
    def double(n: int) -> int:
        return n * 2

    @mcp.tool()
    def refuse() -> str:
        raise SDKToolError("on purpose")

    @mcp.resource("note://{name}", annotations=Annotations(audience=["user"]), meta={"ttl": 5})
    def note(name: str) -> str:
        return f"note {name}"

    @mcp.prompt()
    def ask(topic: str) -> str:
        return f"About {topic}"

    async def subscribe(ctx, params):
        SUBCLASS_SEEN.append(("subscribe", params.uri, ctx.session == ctx.session, hash(ctx.session) is not None))
        return EmptyResult()

    mcp._lowlevel_server.add_request_handler("resources/subscribe", SubscribeRequestParams, subscribe)

    class Aliased(Tool):
        async def run(self, arguments, context, convert_result=False):
            if "number" in arguments:
                arguments["n"] = arguments.pop("number")
            return await super().run(arguments, context, convert_result)

    def triple(n: int) -> int:
        return n * 3

    metadata = func_metadata(triple)
    mcp._tool_manager._tools["alpha"] = Aliased(
        fn=triple, name="alpha", description="Times three.", fn_metadata=metadata,
        parameters=metadata.arg_model.model_json_schema(), is_async=False)
    return mcp


SUBCLASS_SEEN = []


@unittest.skipUnless(_has_pydantic(), "needs pydantic, as the servers that do this have it")
class SDKSubclass(Served):
    """`MCPServer` subclasses, extensions, low-level handlers and `Tool` objects (mcp 2.x)."""

    build = staticmethod(sdk_subclass_server)

    def test_list_tools_order_is_the_subclass_order(self):
        self.assertEqual([t["name"] for t in tools(self.client).values()], ["alpha", "double", "refuse", "zeta"])

    def test_call_tool_override_sees_crashes(self):
        self.assertEqual(self.error_text("zeta"), "Error executing tool zeta: the reason")
        self.assertEqual(self.error_text("refuse"), "Error executing tool refuse: on purpose")
        self.assertIn("validation error", self.error_text("double", {"n": "x"}))

    def test_extension_settings_and_interceptor(self):
        self.assertEqual(self.client.init["capabilities"]["extensions"], {"io.example/stamp": {"key": "stamped"}})
        result = self.client.request("tools/call", {"name": "double", "arguments": {"n": 4}, "_meta": {"ask": "a"}})
        self.assertEqual(result["structuredContent"], {"result": 8})
        self.assertEqual(result["_meta"], {"stamped": "double", "asked": "a"})   # the request's `_meta` is read
        self.assertNotIn("_meta", self.client.call("alpha", {"n": 1}))

    def test_tool_object_with_its_own_run(self):
        listed = tools(self.client)["alpha"]
        self.assertEqual(listed["description"], "Times three.")
        self.assertEqual(listed["inputSchema"]["required"], ["n"])
        self.assertEqual(self.client.call("alpha", {"number": 5})["content"][0]["text"], "15")
        self.assertIn("validation error", self.error_text("alpha", {}))

    def test_read_and_prompt_overrides(self):
        del SUBCLASS_SEEN[:]
        read = self.client.request("resources/read", {"uri": "note://a"})["contents"][0]
        self.assertEqual((read["text"], read["_meta"]), ("note a", {"ttl": 5}))
        prompt = self.client.request("prompts/get", {"name": "ask", "arguments": {"topic": "t"}})
        self.assertEqual(prompt["messages"][0]["content"]["text"], "About t")
        self.assertEqual(SUBCLASS_SEEN, [("read", "note://a"), ("prompt", "ask")])
        template = self.client.request("resources/templates/list")["resourceTemplates"][0]
        self.assertEqual(template["annotations"], {"audience": ["user"]})

    def test_subscribe_handler_keeps_the_subscription(self):
        del SUBCLASS_SEEN[:]
        self.assertTrue(self.client.init["capabilities"]["resources"]["subscribe"])
        # A template URI: the server's handler decides, not the engine's table of static resources.
        self.assertEqual(self.client.request("resources/subscribe", {"uri": "note://b"}), {})
        self.assertEqual(SUBCLASS_SEEN, [("subscribe", "note://b", True, True)])
        self.assertNotIn("io.tower-mcp/sdk-requests", tools(self.client))


@unittest.skipUnless(_has_pydantic(), "needs pydantic, as the servers that do this have it")
class SDK22(unittest.TestCase):
    """`TOWER_MCP_SDK_VERSION=2.2.0`: the conventions of mcp 2.0 to 2.2."""

    def test_conventions_follow_the_stated_release(self):
        os.environ["TOWER_MCP_SDK_VERSION"] = "2.2.0"
        try:
            server = MCPServer("old")
        finally:
            del os.environ["TOWER_MCP_SDK_VERSION"]
        self.assertEqual(server._conv.engine["experimentalCapabilities"], {})
        self.assertEqual(server._conv.engine["unknownPromptCode"], 0)
        self.assertEqual(server._conv.engine["missingPromptArgumentsCode"], 0)
        error = server._conv.prompt_error("p", ValueError("why"), False)
        self.assertEqual((error.code, str(error)), (0, "why"))
        # What the prompt function raises: mcp 2.0 to 2.3 say only that rendering failed.
        error = server._conv.prompt_error("p", ValueError("why"))
        self.assertEqual((error.code, str(error)), (0, "Error rendering prompt p"))
        self.assertNotIn("experimentalCapabilities", MCPServer("new")._conv.engine)


if __name__ == "__main__":
    unittest.main()
