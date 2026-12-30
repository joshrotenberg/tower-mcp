"""FastMCP features beyond tools, resources and prompts, as `tower_mcp.fastmcp`
serves them: middleware, visibility, tool search, mounted titles, skills,
file resources, `{path*}` templates, and a few conventions of FastMCP 4.

Run from ``bindings/python``::

    .venv/bin/python -m unittest discover -s tests -v
"""

import json
import os
import pathlib
import sys
import tempfile
import unittest
from typing import Annotated, Optional

sys.path.insert(0, os.path.dirname(__file__))

from _client import RpcError  # noqa: E402
from test_api import Running  # noqa: E402

from tower_mcp import _compat  # noqa: E402
from tower_mcp.fastmcp import Context, FastMCP  # noqa: E402
from tower_mcp.fastmcp.exceptions import ResourceError, ToolError  # noqa: E402
from tower_mcp.fastmcp.resources import FileResource  # noqa: E402
from tower_mcp.fastmcp.server.lifespan import lifespan  # noqa: E402
from tower_mcp.fastmcp.server.middleware import Middleware  # noqa: E402
from tower_mcp.fastmcp.server.transforms import Visibility  # noqa: E402
from tower_mcp.fastmcp.server.transforms.search import BM25SearchTransform  # noqa: E402
from tower_mcp.fastmcp.skills import Skill  # noqa: E402
from tower_mcp.fastmcp.skills.provider import SkillCatalogProvider, SkillsDirectoryProvider  # noqa: E402
from tower_mcp.fastmcp.tools import ToolResult  # noqa: E402
import tower_mcp.types as mt  # noqa: E402

try:
    import pydantic
except ImportError:
    pydantic = None


class Served(unittest.TestCase):
    """One server per test class, built by `build()`."""

    @classmethod
    def setUpClass(cls):
        cls.running = Running(cls.build())
        cls.client = cls.running.client()

    @classmethod
    def tearDownClass(cls):
        cls.running.stop()

    def names(self):
        return [t["name"] for t in self.client.request("tools/list")["tools"]]


class Conventions(Served):
    @classmethod
    def build(cls):
        mcp = FastMCP("conv", icons=[mt.Icon(src="/logo.png", mime_type="image/png")])

        @mcp.tool
        def documented(first: str, ctx: Optional[Context] = None) -> str:
            """Summary.

            Args:
                first: starts here
                    and goes on, indented
                  less indented
            """
            return "ctx" if ctx is not None else "none"

        @mcp.resource("memory://{project}/{path*}")
        def note(project: str, path: str) -> str:
            if project == "broken":
                class Gone(ResourceError):
                    pass
                raise Gone("no such project")
            return f"{project}:{path}"

        @mcp.prompt
        def ask(topic: Annotated[str, "what about"], count: int = 1) -> str:
            if topic == "tool":
                raise ToolError("a tool failed inside")
            return topic * count
        return mcp

    def test_capabilities_and_empty_lists(self):
        caps = self.client.init["capabilities"]
        self.assertEqual(caps["resources"].get("listChanged"), True)
        self.assertIn("prompts", caps)
        self.assertEqual(self.client.request("resources/list")["resources"], [])

    def test_icons(self):
        self.assertEqual(self.client.init["serverInfo"]["icons"], [{"src": "/logo.png", "mimeType": "image/png"}])

    def test_optional_context_is_the_context(self):
        tool = self.client.request("tools/list")["tools"][0]
        self.assertEqual(list(tool["inputSchema"]["properties"]), ["first"])
        self.assertEqual(self.client.text("documented", {"first": "x"}), "ctx")

    def test_docstring_continuation_keeps_its_extra_indent(self):
        tool = self.client.request("tools/list")["tools"][0]
        self.assertEqual(tool["inputSchema"]["properties"]["first"]["description"],
                         "starts here\nand goes on, indented\nless indented")

    def test_wildcard_template(self):
        listed = self.client.request("resources/templates/list")["resourceTemplates"]
        self.assertEqual([t["uriTemplate"] for t in listed], ["memory://{project}/{path*}"])
        read = self.client.request("resources/read", {"uri": "memory://lab/notes/deep/a.md"})
        self.assertEqual(read["contents"][0]["text"], "lab:notes/deep/a.md")

    def test_own_errors_keep_their_message(self):
        with self.assertRaises(RpcError) as raised:
            self.client.request("resources/read", {"uri": "memory://broken/x"})
        self.assertEqual(raised.exception.message, "no such project")
        with self.assertRaises(RpcError) as raised:
            self.client.request("prompts/get", {"name": "ask", "arguments": {"topic": "tool"}})
        self.assertEqual(raised.exception.message, "a tool failed inside")

    def test_annotated_str_prompt_argument_gets_the_schema_note(self):
        prompt = self.client.request("prompts/list")["prompts"][0]
        topic = prompt["arguments"][0]
        if pydantic is not None:
            self.assertIn("Provide a value matching the following JSON schema", topic["description"])
        with self.assertRaises(RpcError) as raised:
            self.client.request("prompts/get", {"name": "ask", "arguments": {"topic": "x", "count": "many"}})
        self.assertIn("to expected type", raised.exception.message)


class Recorder(Middleware):
    def __init__(self):
        self.seen = []

    async def on_call_tool(self, context, call_next):
        self.seen.append(context.message.name)
        arguments = context.message.arguments or {}
        if isinstance(arguments.get("items"), str):
            # Middleware may rewrite the arguments before they are validated.
            context = context.copy(message=mt.CallToolRequestParams(
                name=context.message.name, arguments={**arguments, "items": json.loads(arguments["items"])}))
        try:
            return await call_next(context)
        except ToolError as error:
            tool = await context.fastmcp_context.fastmcp.get_tool(context.message.name)
            if tool is None or not (tool.output_schema or {}).get("x-fastmcp-wrap-result"):
                raise
            return ToolResult(content=str(error), structured_content={"result": str(error)}, is_error=True)


class MiddlewareAndSearch(Served):
    @classmethod
    def build(cls):
        cls.recorder = Recorder()
        child = FastMCP("child")

        @child.tool(tags={"math"})
        def add_numbers(a: int, b: int) -> int:
            """Add two numbers."""
            return a + b

        @child.tool
        def count(items: list[str]) -> str:
            """Count the items of a list."""
            if not items:
                raise ValueError("nothing to count")
            return str(len(items))

        mcp = FastMCP("root")
        mcp.mount(child, namespace="calc")

        @mcp.tool
        def pinned() -> str:
            """Always listed."""
            return "here"

        @mcp.tool(tags={"writes"})
        def remove_everything() -> str:
            return "gone"

        mcp.add_middleware(cls.recorder)
        mcp.local_provider.add_transform(Visibility(False, tags={"writes"}))
        mcp.add_transform(BM25SearchTransform(max_results=3, always_visible=["pinned"]))
        return mcp

    def test_listing_shows_pinned_and_synthetic_tools_only(self):
        self.assertEqual(self.names(), ["pinned", "search_tools", "call_tool"])

    def test_search_finds_a_hidden_tool_with_its_namespaced_title(self):
        found = self.client.call("search_tools", {"query": "add two numbers"})["structuredContent"]["result"]
        self.assertEqual(found[0]["name"], "calc_add_numbers")
        self.assertEqual(found[0]["title"], "Calc Add Numbers")
        self.assertEqual(found[0]["_meta"]["fastmcp"]["tags"], ["math"])
        self.assertTrue(found[0]["outputSchema"]["x-fastmcp-wrap-result"])

    def test_hidden_tool_is_callable_directly_and_through_the_proxy(self):
        self.assertEqual(self.client.call("calc_add_numbers", {"a": 2, "b": 3})["structuredContent"], {"result": 5})
        proxied = self.client.call("call_tool", {"name": "calc_add_numbers", "arguments": {"a": 4, "b": 5}})
        self.assertEqual(proxied["structuredContent"], {"result": 9})
        self.assertIn("calc_add_numbers", self.recorder.seen)

    def test_disabled_tool_is_gone(self):
        result = self.client.call("remove_everything")
        self.assertTrue(result["isError"])
        self.assertIn("Unknown tool", result["content"][0]["text"])

    def test_middleware_rewrites_arguments_and_turns_errors_into_results(self):
        self.assertEqual(self.client.text("calc_count", {"items": "[\"a\", \"b\"]"}), "2")
        failed = self.client.call("calc_count", {"items": []})
        self.assertTrue(failed["isError"])
        # The child's own name is in the error, as with a mounted FastMCP server.
        self.assertEqual(failed["structuredContent"], {"result": "Error calling tool 'count': nothing to count"})

    def test_invalid_arguments_are_not_a_tool_error_for_middleware(self):
        result = self.client.call("calc_add_numbers", {"a": "x", "b": 1})
        self.assertTrue(result["isError"])
        self.assertNotIn("structuredContent", result)


class Skills(Served):
    SKILL = "---\nname: brewing\ndescription: How to brew.\n---\n\n# Brewing\n"

    @classmethod
    def build(cls):
        cls.dir = tempfile.TemporaryDirectory()
        root = pathlib.Path(cls.dir.name)
        (root / "brewing" / "references").mkdir(parents=True)
        (root / "brewing" / "SKILL.md").write_text(cls.SKILL)
        (root / "brewing" / "references" / "ratios.md").write_text("1:16\n")
        (root / "page.md").write_text("# Page\n")
        cls.changing = {}

        class Changing(SkillCatalogProvider):
            async def load_skills(self):
                return dict(cls.changing)

        mcp = FastMCP("skills")
        mcp.add_resource(FileResource(uri="docs://page", name="page", path=root / "page.md",
                                      mime_type="text/markdown", description="A page."))
        mcp.add_provider(SkillsDirectoryProvider(root))
        mcp.add_provider(Changing())

        @mcp.tool
        def publish() -> str:
            cls.changing["team/tea"] = Skill.from_files(
                {"SKILL.md": "---\nname: tea\ndescription: Steeping.\n---\n"})
            return "ok"
        return mcp

    @classmethod
    def tearDownClass(cls):
        super().tearDownClass()
        cls.dir.cleanup()

    def uris(self):
        return [r["uri"] for r in self.client.request("resources/list")["resources"]]

    def test_1_files_and_manifest_are_resources(self):
        self.assertIn("io.modelcontextprotocol/skills", self.client.init["capabilities"]["extensions"])
        self.assertEqual(self.uris(), ["docs://page", "skill://brewing/SKILL.md",
                                       "skill://brewing/references/ratios.md", "skill://brewing/_manifest"])
        listed = {r["uri"]: r for r in self.client.request("resources/list")["resources"]}
        self.assertEqual(listed["skill://brewing/SKILL.md"]["description"], "How to brew.")
        self.assertEqual(listed["skill://brewing/_manifest"]["description"], "File listing for brewing")
        read = self.client.request("resources/read", {"uri": "skill://brewing/_manifest"})["contents"][0]
        manifest = json.loads(read["text"])
        self.assertEqual(manifest["skill"], "brewing")
        self.assertEqual([f["path"] for f in manifest["files"]], ["SKILL.md", "references/ratios.md"])
        self.assertEqual(manifest["files"][0]["size"], len(self.SKILL))
        self.assertTrue(manifest["files"][0]["hash"].startswith("sha256:"))
        page = self.client.request("resources/read", {"uri": "docs://page"})["contents"][0]
        self.assertEqual((page["mimeType"], page["text"]), ("text/markdown", "# Page\n"))

    def test_2_a_changing_provider_is_followed_after_a_tool_call(self):
        self.assertNotIn("skill://team/tea/SKILL.md", self.uris())
        self.client.call("publish")
        self.assertIn("skill://team/tea/SKILL.md", self.uris())

    def test_skill_frontmatter_is_checked(self):
        with self.assertRaises(ValueError):
            Skill.from_files({"SKILL.md": "---\nname: Not Valid\ndescription: x\n---\n"})
        with self.assertRaises(ValueError):
            Skill.from_files({"notes.md": "x"})


class Lifespans(unittest.TestCase):
    def test_decorated_lifespans_compose(self):
        import asyncio
        events = []

        @lifespan
        async def first(server):
            events.append("first in")
            yield {"a": 1}
            events.append("first out")

        @lifespan
        async def second(server):
            events.append("second in")
            yield {"b": 2}
            events.append("second out")

        async def run():
            async with (first | second)(None) as state:
                return state
        self.assertEqual(asyncio.run(run()), {"a": 1, "b": 2})
        self.assertEqual(events, ["first in", "second in", "second out", "first out"])


class ErrorWording(unittest.TestCase):
    def test_missing_argument_is_worded_as_for_the_function(self):
        if pydantic is None:
            self.skipTest("pydantic is not installed")
        mcp = FastMCP("w")

        @mcp.tool
        def numbered(kind: str, number: int) -> str:
            return kind
        validate = mcp._tools[0][1][0].arguments.validate
        with self.assertRaises(Exception) as raised:
            validate({"kind": "x"})
        self.assertIn("Missing required argument", str(raised.exception))
        self.assertIsInstance(_compat.context_parameter(lambda ctx: None), type(None))


if __name__ == "__main__":
    unittest.main()
