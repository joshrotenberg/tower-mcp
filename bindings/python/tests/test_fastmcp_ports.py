"""What ports of real FastMCP servers needed beyond `test_compat.py`: `Tool.from_function`,
`fastmcp.settings`, a plain `def` tool that returns an awaitable, null defaults, bound methods,
FastMCP 3.x's conventions (`tower_mcp.fastmcp.v3`), and the client and tool proxy.

    .venv/bin/python -m unittest discover -s tests -v
"""

import asyncio
import datetime
import functools
import os
import sys
import typing
import unittest

sys.path.insert(0, os.path.dirname(__file__))

from _client import RpcError  # noqa: E402
from test_api import Running  # noqa: E402
from test_compat import Served, tools  # noqa: E402

from tower_mcp import _compat  # noqa: E402
from tower_mcp.fastmcp import FastMCP, settings  # noqa: E402
from tower_mcp.fastmcp.client import Client  # noqa: E402
from tower_mcp.fastmcp.exceptions import ToolError  # noqa: E402
from tower_mcp.fastmcp.prompts import Prompt  # noqa: E402
from tower_mcp.fastmcp.server.dependencies import get_context  # noqa: E402
from tower_mcp.fastmcp.server.proxy import ProxyClient  # noqa: E402
from tower_mcp.fastmcp.tools import Tool  # noqa: E402
from tower_mcp.fastmcp.v3 import FastMCP as FastMCP3  # noqa: E402
from tower_mcp.types import TextContent, ToolAnnotations  # noqa: E402


class Backend:
    """Tools that are bound methods, one of them written with `functools.wraps`."""

    def lookup(self, key: str, limit: int = 3) -> str:
        """Look a key up."""
        return f"{key}:{limit}"

    @functools.wraps(lookup)
    async def lookup_async(self, key: str, limit: int = 3) -> str:
        return self.lookup(key, limit)


async def double(n: int) -> int:
    await asyncio.sleep(0)
    return n * 2


def server_4():
    mcp = FastMCP("ports", version="1.0")
    mcp.add_tool(Tool.from_function(Backend().lookup_async, name="lookup", description="Given.",
                                    annotations=ToolAnnotations(readOnlyHint=True)))
    mcp.add_prompt(Prompt.from_function(lambda: "hello", name="hello", description="Says hello."))

    @mcp.tool
    def not_awaited(n: int):
        "A plain def that returns the coroutine of an async def."
        return double(n)

    @mcp.tool
    def optional(a: str = None, b: typing.Optional[str] = None, c=None, d: int = 0) -> str:
        return repr((a, b, c, d))

    @mcp.tool
    def when() -> datetime.date:
        return datetime.date(2024, 2, 29)

    @mcp.tool
    def empty_heading(x: int) -> int:
        """Summary.

        Args:
            x: a number

        Returns:
        Not indented, so not a section body.
        """
        return x

    return mcp


class FromPorts(Served):
    build = staticmethod(server_4)

    def test_tool_from_function_keeps_its_options(self):
        tool = tools(self.client)["lookup"]
        self.assertEqual(tool["description"], "Given.")
        self.assertEqual(tool["annotations"], {"readOnlyHint": True})
        self.assertEqual(self.client.text("lookup", {"key": "k"}), "k:3")

    def test_bound_method_written_with_wraps_has_no_self(self):
        schema = tools(self.client)["lookup"]["inputSchema"]
        self.assertEqual(sorted(schema["properties"]), ["key", "limit"])
        self.assertEqual(schema["required"], ["key"])

    def test_prompt_from_function(self):
        prompt = self.client.request("prompts/list")["prompts"][0]
        self.assertEqual((prompt["name"], prompt["description"]), ("hello", "Says hello."))
        got = self.client.request("prompts/get", {"name": "hello"})
        self.assertEqual(got["messages"][0]["content"]["text"], "hello")

    def test_awaitable_returned_by_a_plain_def_is_awaited(self):
        self.assertEqual(self.client.text("not_awaited", {"n": 21}), "42")

    def test_null_default_is_left_out_where_the_type_rejects_null(self):
        props = tools(self.client)["optional"]["inputSchema"]["properties"]
        self.assertNotIn("default", props["a"])
        self.assertIsNone(props["b"]["default"])
        self.assertIsNone(props["c"]["default"])
        self.assertEqual(props["d"]["default"], 0)
        self.assertNotIn("required", tools(self.client)["optional"]["inputSchema"])
        self.assertEqual(self.client.text("optional"), "(None, None, None, 0)")

    def test_a_date_is_plain_text(self):
        self.assertEqual(self.client.text("when"), "2024-02-29")

    def test_empty_heading_after_a_section_is_not_description(self):
        self.assertEqual(tools(self.client)["empty_heading"]["description"], "Summary.")

    def test_accepts_null(self):
        accepts = _compat._accepts_null
        self.assertFalse(accepts({"type": "string"}, {}))
        self.assertTrue(accepts({"anyOf": [{"type": "string"}, {"type": "null"}]}, {}))
        self.assertTrue(accepts({}, {}))
        self.assertTrue(accepts({"type": ["integer", "null"]}, {}))
        self.assertFalse(accepts({"$ref": "#/$defs/P"}, {"P": {"type": "object", "properties": {}}}))
        self.assertFalse(accepts({"enum": ["a", "b"]}, {}))


class WithoutLoop(unittest.TestCase):
    def test_awaitable_is_settled_without_a_server_loop(self):
        mcp = FastMCP("no-loop")

        @mcp.tool
        def not_awaited(n: int):
            return double(n)

        call = mcp._tools[0][1][0]
        self.assertFalse(mcp._needs_loop())
        self.assertEqual(call({"n": 4}).value["content"][0]["text"], "8")


class Small(unittest.TestCase):
    def test_settings(self):
        self.assertEqual((settings.sse_path, settings.message_path, settings.debug), ("/sse", "/messages/", False))
        self.assertIsNone(settings.enable_subscriptions_listen)
        settings.anything = 1
        self.assertEqual(settings.anything, 1)
        del settings.anything

    def test_get_context_outside_a_request(self):
        with self.assertRaises(RuntimeError):
            get_context()


def server_3():
    mcp = FastMCP3("three", version="3.4.18")

    @mcp.tool
    def plain_name(a: str = None) -> str:
        return str(a)

    @mcp.tool(annotations={"title": "From Annotations", "readOnlyHint": True})
    def annotated() -> str:
        return "x"

    @mcp.tool
    def when() -> datetime.date:
        return datetime.date(2024, 2, 29)

    @mcp.tool
    def text() -> str:
        return "as is"

    @mcp.resource("res://broken")
    def broken() -> str:
        raise ValueError("bad read")

    @mcp.resource("res://table/{n}")
    def table(n: int) -> str:
        return str(n * 2)

    @mcp.prompt
    def ask(count: int, topic: str = "x") -> str:
        return f"{count} {topic}"

    @mcp.prompt
    def failing() -> str:
        raise ValueError("no prompt")

    return mcp


class FastMCP3Conventions(Served):
    build = staticmethod(server_3)

    def code_of(self, method, params):
        with self.assertRaises(RpcError) as caught:
            self.client.request(method, params)
        return caught.exception.code, caught.exception.message

    def test_capabilities(self):
        capabilities = self.client.init["capabilities"]
        self.assertEqual(capabilities["experimental"], {})
        for name in ("tools", "resources", "prompts", "logging"):
            self.assertIn(name, capabilities)

    def test_no_title_from_the_name(self):
        listed = tools(self.client)
        self.assertNotIn("title", listed["plain_name"])
        self.assertEqual(listed["annotated"]["title"], "From Annotations")

    def test_null_default_is_kept(self):
        prop = tools(self.client)["plain_name"]["inputSchema"]["properties"]["a"]
        self.assertIn("default", prop)
        self.assertIsNone(prop["default"])

    def test_a_value_that_is_not_a_str_is_json_text(self):
        result = self.client.call("when")
        self.assertEqual(result["content"][0]["text"], '"2024-02-29"')
        self.assertEqual(result["structuredContent"], {"result": "2024-02-29"})
        self.assertEqual(self.client.text("text"), "as is")

    def test_read_and_prompt_errors_have_code_zero(self):
        self.assertEqual(self.code_of("resources/read", {"uri": "res://broken"}),
                         (0, "Error reading resource 'res://broken': bad read"))
        self.assertEqual(self.code_of("resources/read", {"uri": "res://table/seven"}),
                         (0, "Error reading resource 'res://table/seven': "
                             "invalid literal for int() with base 10: 'seven'"))
        self.assertEqual(self.code_of("prompts/get", {"name": "failing"}),
                         (0, "Error rendering prompt 'failing': no prompt"))
        self.assertEqual(self.code_of("prompts/get", {"name": "none"})[0], 0)
        self.assertEqual(self.code_of("prompts/get", {"name": "ask"})[0], 0)
        self.assertEqual(self.client.request("resources/read", {"uri": "res://table/4"})["contents"][0]["text"], "8")

    def test_unknown_resource_has_its_own_code(self):
        self.assertEqual(self.code_of("resources/read", {"uri": "res://none"})[0], -32002)

    def test_prompt_argument_note(self):
        prompt = {p["name"]: p for p in self.client.request("prompts/list")["prompts"]}["ask"]
        self.assertEqual(prompt["arguments"][0]["description"],
                         'Provide as a JSON string matching the following schema: {"type":"integer"}')
        self.assertNotIn("description", prompt["arguments"][1])


def remote_server():
    mcp = FastMCP("remote", version="1.0")

    @mcp.tool(annotations={"readOnlyHint": True})
    def read_page(url: str, max_length: int = 10) -> dict:
        "Read a page."
        if not url.startswith("https://"):
            raise ToolError("not allowed: " + url)
        return {"url": url, "text": "x" * max_length}

    @mcp.tool
    def other() -> str:
        return "other"

    return mcp


class ClientAndProxy(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.remote = Running(remote_server())
        cls.url = f"http://127.0.0.1:{cls.remote.port}/mcp"
        local = FastMCP3("local")

        async def register():
            remote_tool = await FastMCP3.as_proxy(ProxyClient(cls.url), name="bridge").get_tool("read_page")
            cls.missing = await FastMCP3.as_proxy(ProxyClient(cls.url)).get_tool("nope")
            local.add_tool(Tool.from_tool(remote_tool, name="read_local", description="Local words."))
        asyncio.run(register())
        cls.local = Running(local)
        cls.client = cls.local.client()

    @classmethod
    def tearDownClass(cls):
        cls.local.stop()
        cls.remote.stop()

    def test_client_calls_a_tool(self):
        async def go():
            async with Client(self.url) as client:
                names = [tool.name for tool in await client.list_tools()]
                result = await client.call_tool("read_page", {"url": "https://a", "max_length": 2})
                with self.assertRaises(ToolError) as caught:
                    await client.call_tool("read_page", {"url": "ftp://a"})
                quiet = await client.call_tool("read_page", {"url": "ftp://a"}, raise_on_error=False)
            return names, result, str(caught.exception), quiet
        names, result, error, quiet = asyncio.run(go())
        self.assertEqual(names, ["read_page", "other"])
        self.assertFalse(result.is_error)
        self.assertIsInstance(result.content[0], TextContent)
        self.assertEqual(result.structured_content, {"url": "https://a", "text": "xx"})
        self.assertEqual(error, "not allowed: ftp://a")
        self.assertTrue(quiet.is_error)

    def test_client_must_be_entered(self):
        with self.assertRaises(RuntimeError):
            asyncio.run(Client(self.url).list_tools())

    def test_proxied_tool_is_listed_with_the_remote_definition(self):
        self.assertIsNone(self.missing)
        tool = tools(self.client)["read_local"]
        self.assertEqual(tool["description"], "Local words.")
        self.assertEqual(tool["annotations"], {"readOnlyHint": True})
        self.assertEqual(sorted(tool["inputSchema"]["properties"]), ["max_length", "url"])
        self.assertEqual(tool["inputSchema"]["required"], ["url"])

    def test_proxied_tool_answers_what_the_remote_answers(self):
        result = self.client.call("read_local", {"url": "https://a", "max_length": 3})
        self.assertEqual(result["structuredContent"], {"url": "https://a", "text": "xxx"})
        self.assertFalse(result.get("isError"))
        failed = self.client.call("read_local", {"url": "ftp://a"})
        self.assertTrue(failed["isError"])
        self.assertEqual(failed["content"][0]["text"], "not allowed: ftp://a")

    def test_proxied_tool_rejects_arguments_the_remote_does_not_declare(self):
        failed = self.client.call("read_local", {"url": "https://a", "extra": 1})
        self.assertTrue(failed["isError"])
        self.assertEqual(failed["content"][0]["text"],
                         "Error calling tool 'read_local': Got unexpected keyword argument(s): extra")


if __name__ == "__main__":
    unittest.main()
