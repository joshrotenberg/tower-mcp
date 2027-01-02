"""The public API beyond plain tools: context operations, client requests,
input-required results, runtime registration, skills and server options.

Run from ``bindings/python``::

    .venv/bin/python -m unittest discover -s tests -v
"""

import asyncio
import json
import os
import subprocess
import sys
import threading
import time
import unittest

sys.path.insert(0, os.path.dirname(__file__))

from _client import Client, RpcError  # noqa: E402

import tower_mcp  # noqa: E402
from tower_mcp import (  # noqa: E402
    Context, Image, InputRequired, McpError, Server, ToolError, elicit_request, roots_request,
    sample_request,
)

NAME_FORM = {"type": "object", "properties": {"name": {"type": "string"}}, "required": ["name"]}


class Running:
    """A server started on a free port, with an event loop for async handlers."""

    def __init__(self, server, **http):
        self.loop = asyncio.new_event_loop()
        self.thread = threading.Thread(target=self.loop.run_forever, daemon=True)
        self.thread.start()
        self.handle = server.start("http", port=0, loop=self.loop, **http)
        self.port = self.handle.port

    def client(self, version="2025-11-25", **kw):
        return Client(self.port, version, **kw)

    def stop(self):
        self.handle.stop()
        self.loop.call_soon_threadsafe(self.loop.stop)
        self.thread.join(2)


def build():
    server = Server(
        "tests", "1.2.3", request_state_key="a-test-key-that-is-long-enough-000", dynamic=True,
        list_ttl_ms=5000, logging_deprecated={"since": "2026-07-28", "message": "use results"},
        skills_directory_read=True)

    @server.tool
    def echo(text: str) -> str:
        "Echo the text."
        return text

    @server.tool
    async def aecho(text: str) -> str:
        await asyncio.sleep(0)
        return text

    @server.tool
    def structured(a: int, b: int = 2) -> dict:
        return {"sum": a + b}

    @server.tool
    def fails():
        raise ToolError("nope")

    @server.tool
    async def afails():
        raise ValueError("async nope")

    @server.tool
    def rpc_error():
        raise McpError(-32001, "custom", {"why": "test"})

    @server.tool
    def picture():
        return ["caption", Image(b"\x89PNG", "image/png")]

    @server.tool
    def reports(ctx: Context) -> str:
        ctx.progress(1, 2, "half")
        ctx.info("hello", logger="tests")
        ctx.log("warning", {"k": 1})
        return "done"

    @server.tool
    async def areports(ctx: Context) -> str:
        await ctx.progress(1, 2, "half")
        await ctx.info("hello")
        return "done"

    @server.tool
    def who(ctx: Context) -> dict:
        return {
            "client": (ctx.client_info or {}).get("name"),
            "meta": ctx.request_meta,
            "per_request": ctx.per_request_meta is not None,
            "caps": sorted(ctx.client_capabilities or {}),
            "can_sample": ctx.can_sample,
            "can_elicit": ctx.can_elicit,
            "cancelled": ctx.is_cancelled(),
            "has_id": ctx.request_id is not None,
        }

    @server.tool
    def ask(ctx: Context) -> str:
        answer = ctx.elicit("Your name?", {"name": str})
        return f"{answer['action']}:{answer.get('content', {}).get('name')}"

    @server.tool
    async def aask(ctx: Context) -> str:
        answer = await ctx.elicit("Your name?", NAME_FORM)
        return f"{answer['action']}:{answer.get('content', {}).get('name')}"

    @server.tool
    async def think(ctx: Context, question: str) -> str:
        result = await ctx.sample(question, max_tokens=10, system_prompt="be brief")
        return result["content"]["text"]

    @server.tool
    def think_sync(ctx: Context) -> str:
        return ctx.sample(["a", {"role": "assistant", "content": "b"}])["content"]["text"]

    @server.tool
    def roots(ctx: Context) -> str:
        return ",".join(root["uri"] for root in ctx.list_roots()["roots"])

    @server.tool(mrtr=True)
    def greet(ctx: Context):
        answers = ctx.input_responses or {}
        if "who" in answers:
            return f"Hello, {answers['who']['content']['name']}!"
        return InputRequired(who=elicit_request("Your name?", NAME_FORM))

    @server.tool(mrtr=True)
    async def rounds(ctx: Context):
        state = ctx.decode_state()
        if state is None:
            return ctx.input_required(
                {"first": sample_request("one", max_tokens=5)}, second=roots_request(),
                state={"round": 1})
        return f"round {state['round']} with {sorted(ctx.input_responses or {})}"

    @server.tool
    def not_mrtr():
        return InputRequired(who=elicit_request("Your name?"))

    @server.tool(requires={"sampling": {}})
    def needs_sampling() -> str:
        return "ok"

    @server.tool(task_support="optional")
    def slow() -> str:
        return "ok"

    @server.resource("test://text", mime_type="text/plain")
    def text() -> str:
        return "content"

    @server.resource("test://item/{id}")
    async def item(id: str, ctx: Context) -> dict:
        return {"id": id, "client": (ctx.client_info or {}).get("name")}

    @server.resource("test://denied")
    def denied():
        raise McpError(-32001, "custom", {"why": "test"})

    @server.prompt
    async def broken():
        raise ValueError("no prompt today")

    @server.resource("test://gated")
    def gated(ctx: Context):
        if "ok" in (ctx.input_responses or {}):
            return "unlocked"
        return InputRequired(ok=elicit_request("Unlock?", {"yes": bool}))

    @server.prompt
    def hello(name: str, ctx: Context):
        return {"description": "says hello", "messages": [f"Hello {name}", {"role": "assistant", "content": "Hi"}]}

    @server.prompt
    async def gated_prompt(ctx: Context):
        if "ok" in (ctx.input_responses or {}):
            return "go"
        return InputRequired(ok=roots_request())

    @server.completion
    def complete(params):
        return [params["argument"]["value"] + "-1", params["argument"]["value"] + "-2"]

    server.skill("notes", "---\nname: notes\ndescription: Take notes\n---\n\n# Notes\n",
                 files={"templates/a.md": "A", "data.bin": b"\x00\x01"})
    server.skill("hidden", "---\nname: hidden\ndescription: Not listed\n---\n", listed=False)
    return server


class ApiTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = build()
        cls.running = Running(cls.server, sampling=True, response_headers={"X-Served-By": "tests"})
        cls.session = cls.running.client()
        cls.session.on_request = cls.answer
        cls.final = cls.running.client("2026-07-28")

    @classmethod
    def tearDownClass(cls):
        cls.running.stop()

    @staticmethod
    def answer(method, params):
        if method == "elicitation/create":
            assert params["requestedSchema"]["properties"]["name"] == {"type": "string"}, params
            assert params["requestedSchema"]["required"] == ["name"], params
            return {"action": "accept", "content": {"name": "Ada"}}
        if method == "sampling/createMessage":
            said = params["messages"][-1]["content"]["text"]
            return {"role": "assistant", "model": "m", "content": {"type": "text", "text": f"re:{said}"}}
        if method == "roots/list":
            return {"roots": [{"uri": "file:///a"}, {"uri": "file:///b"}]}
        raise AssertionError(method)

    # -- handlers -------------------------------------------------------------
    def test_sync_and_async_tools(self):
        for client in (self.session, self.final):
            self.assertEqual(client.text("echo", {"text": "hi"}), "hi")
            self.assertEqual(client.text("aecho", {"text": "hi"}), "hi")
            result = client.call("structured", {"a": 1})
            self.assertEqual(result["structuredContent"], {"sum": 3})
            self.assertEqual(json.loads(result["content"][0]["text"]), {"sum": 3})

    def test_content_blocks(self):
        content = self.session.call("picture")["content"]
        self.assertEqual(content[0], {"type": "text", "text": "caption"})
        self.assertEqual((content[1]["type"], content[1]["mimeType"]), ("image", "image/png"))

    def test_errors(self):
        for name, text in (("fails", "nope"), ("afails", "async nope")):
            result = self.session.call(name)
            self.assertTrue(result["isError"])
            self.assertEqual(result["content"][0]["text"], text)
        # The engine reports every failure of a tool as a result with isError.
        result = self.session.call("rpc_error")
        self.assertTrue(result["isError"])
        self.assertIn("custom", result["content"][0]["text"])
        # Anywhere else McpError is the JSON-RPC error itself.
        with self.assertRaises(RpcError) as raised:
            self.session.request("resources/read", {"uri": "test://denied"})
        self.assertEqual((raised.exception.code, raised.exception.message), (-32001, "custom"))
        self.assertEqual(raised.exception.data, {"why": "test"})
        with self.assertRaises(RpcError) as raised:
            self.session.request("prompts/get", {"name": "broken"})
        self.assertEqual(raised.exception.code, -32603)
        invalid = self.session.call("echo", {"text": 5})  # the engine validates arguments
        self.assertTrue(invalid["isError"])
        self.assertIn("/text", invalid["content"][0]["text"])
        with self.assertRaises(RpcError):
            self.session.call("no_such_tool")

    # -- context ----------------------------------------------------------------
    def test_progress_and_logging(self):
        for name in ("reports", "areports"):
            # Both get them on the call's own response stream (the 2025 session
            # has a GET stream open as well); 2026-07-28 names its log level.
            old = self.running.client().listen()
            self.assertEqual(old.text(name, meta={"progressToken": "p1"}), "done")
            new = self.running.client("2026-07-28")
            self.assertEqual(new.text(name, meta={
                "progressToken": "p2", "io.modelcontextprotocol/logLevel": "debug"}), "done")
            for client in (old, new):
                progress = client.wait_for("notifications/progress")["params"]
                self.assertEqual((progress["progress"], progress["total"], progress["message"]),
                                 (1, 2, "half"), name)
                log = client.wait_for("notifications/message")["params"]
                self.assertEqual((log["level"], log["data"]), ("info", "hello"), name)
        self.assertEqual(old.wait_for("notifications/message")["params"].get("logger"), None)

    def test_progress_and_logging_arrive_on_the_post_response(self):
        # As FastMCP and the SDKs do it: no GET stream is needed, the call's
        # own response is SSE and carries its notifications before the result.
        for name in ("reports", "areports"):
            client = self.running.client()
            self.assertEqual(client.text(name, meta={"progressToken": "p1"}), "done")
            self.assertIn("text/event-stream", client.headers.get("content-type", ""))
            methods = [n["method"] for n in client.notifications]
            self.assertEqual(methods[:2], ["notifications/progress", "notifications/message"], name)
            self.assertEqual(client.notifications[0]["params"],
                             {"progressToken": "p1", "progress": 1.0, "total": 2.0, "message": "half"})
            # Nothing to report against without a token; a quiet call stays JSON.
            quiet = self.running.client()
            self.assertEqual(quiet.text("echo", {"text": "hi"}), "hi")
            self.assertIn("application/json", quiet.headers.get("content-type", ""))
            self.assertEqual(quiet.notifications, [])

    def test_request_facts(self):
        self.assertEqual(json.loads(self.session.text("who", meta={"threadId": "t1"}))["meta"]["threadId"], "t1")
        old = json.loads(self.session.text("who"))
        self.assertEqual(old["client"], "tests")
        self.assertIsNone(old["meta"])
        self.assertFalse(old["per_request"])
        self.assertEqual(old["caps"], ["elicitation", "roots", "sampling"])
        self.assertTrue(old["can_sample"] and old["can_elicit"] and old["has_id"])
        self.assertFalse(old["cancelled"])
        new = json.loads(self.final.text("who"))
        self.assertEqual(new["client"], "tests")
        self.assertTrue(new["per_request"])
        self.assertEqual(new["caps"], ["elicitation", "roots", "sampling"])
        # 2026-07-28 has no server-initiated requests: handlers use InputRequired.
        self.assertFalse(new["can_sample"] or new["can_elicit"])

    def test_elicit_sample_and_roots(self):
        self.assertEqual(self.session.text("ask"), "accept:Ada")
        self.assertEqual(self.session.text("aask"), "accept:Ada")
        self.assertEqual(self.session.text("think", {"question": "why"}), "re:why")
        self.assertEqual(self.session.text("think_sync"), "re:b")
        self.assertEqual(self.session.text("roots"), "file:///a,file:///b")

    def test_client_request_on_final_protocol_fails_cleanly(self):
        result = self.final.call("aask")
        self.assertTrue(result["isError"])

    # -- input-required results ---------------------------------------------------
    def test_input_required_round_trip(self):
        first = self.final.call("greet")
        self.assertEqual(first["resultType"], "input_required")
        request = first["inputRequests"]["who"]
        self.assertEqual(request["method"], "elicitation/create")
        self.assertEqual(request["params"]["requestedSchema"], NAME_FORM)
        second = self.final.call("greet", params={
            "inputResponses": {"who": {"action": "accept", "content": {"name": "Ada"}}}})
        self.assertEqual(second["content"][0]["text"], "Hello, Ada!")

    def test_signed_state(self):
        first = self.final.call("rounds")
        self.assertEqual(sorted(first["inputRequests"]), ["first", "second"])
        self.assertEqual(first["inputRequests"]["first"]["params"]["maxTokens"], 5)
        self.assertEqual(first["inputRequests"]["second"]["method"], "roots/list")
        token = first["requestState"]
        answers = {"first": {"role": "assistant", "model": "m", "content": {"type": "text", "text": "x"}},
                   "second": {"roots": []}}
        done = self.final.call("rounds", params={"inputResponses": answers, "requestState": token})
        self.assertEqual(done["content"][0]["text"], "round 1 with ['first', 'second']")
        tampered = token[:-2] + ("AA" if not token.endswith("AA") else "BB")
        with self.assertRaises(RpcError) as raised:
            self.final.call("rounds", params={"inputResponses": answers, "requestState": tampered})
        self.assertEqual(raised.exception.code, -32602)

    def test_input_required_needs_mrtr(self):
        result = self.final.call("not_mrtr")
        self.assertTrue(result["isError"])
        self.assertIn("mrtr=True", result["content"][0]["text"])

    def test_input_required_from_resources_and_prompts(self):
        first = self.final.request("resources/read", {"uri": "test://gated"})
        self.assertEqual(first["resultType"], "input_required")
        self.assertEqual(first["inputRequests"]["ok"]["params"]["requestedSchema"]["properties"],
                         {"yes": {"type": "boolean"}})
        done = self.final.request("resources/read", {
            "uri": "test://gated", "inputResponses": {"ok": {"action": "accept", "content": {"yes": True}}}})
        self.assertEqual(done["contents"][0]["text"], "unlocked")
        first = self.final.request("prompts/get", {"name": "gated_prompt"})
        self.assertEqual(first["inputRequests"]["ok"]["method"], "roots/list")
        done = self.final.request("prompts/get", {
            "name": "gated_prompt", "inputResponses": {"ok": {"roots": []}}})
        self.assertEqual(done["messages"][0]["content"]["text"], "go")

    # -- tool options ---------------------------------------------------------------
    def test_required_client_capabilities(self):
        self.assertEqual(self.final.text("needs_sampling"), "ok")
        bare = self.running.client("2026-07-28", capabilities={})
        with self.assertRaises(RpcError):
            bare.call("needs_sampling")

    def test_task_support_is_advertised(self):
        tools = {t["name"]: t for t in self.session.request("tools/list")["tools"]}
        self.assertEqual(tools["slow"]["execution"]["taskSupport"], "optional")
        self.assertNotIn("execution", tools["echo"])
        self.assertIn("tasks", self.session.init["capabilities"])

    # -- resources, prompts, completion ---------------------------------------------
    def test_resources(self):
        read = self.session.request("resources/read", {"uri": "test://text"})
        self.assertEqual(read["contents"][0], {"uri": "test://text", "mimeType": "text/plain", "text": "content"})
        item = self.session.request("resources/read", {"uri": "test://item/7"})["contents"][0]
        self.assertEqual(json.loads(item["text"]), {"id": "7", "client": "tests"})
        with self.assertRaises(RpcError):
            self.session.request("resources/read", {"uri": "test://missing"})

    def test_prompts(self):
        got = self.session.request("prompts/get", {"name": "hello", "arguments": {"name": "Ada"}})
        self.assertEqual(got["description"], "says hello")
        self.assertEqual(got["messages"], [
            {"role": "user", "content": {"type": "text", "text": "Hello Ada"}},
            {"role": "assistant", "content": {"type": "text", "text": "Hi"}}])
        listed = {p["name"]: p for p in self.session.request("prompts/list")["prompts"]}
        self.assertEqual(listed["hello"]["arguments"], [{"name": "name", "required": True}])

    def test_completion(self):
        result = self.session.request("completion/complete", {
            "ref": {"type": "ref/prompt", "name": "hello"}, "argument": {"name": "name", "value": "A"}})
        self.assertEqual(result["completion"]["values"], ["A-1", "A-2"])

    # -- server options -------------------------------------------------------------
    def test_server_options(self):
        caps = self.session.init["capabilities"]
        self.assertEqual(self.session.init["serverInfo"]["version"], "1.2.3")
        self.assertIn("completions", caps)
        discovered = self.final.request("server/discover")
        self.assertEqual(discovered["capabilities"]["logging"]["deprecated"]["since"], "2026-07-28")
        self.assertEqual(self.final.request("tools/list")["ttlMs"], 5000)
        self.assertEqual(self.final.headers.get("x-served-by"), "tests")

    def test_skills(self):
        listed = self.final.request("skills/list")["skills"]
        self.assertEqual([s["frontmatter"]["name"] for s in listed], ["notes"])
        uri = listed[0]["uri"]
        self.assertEqual(uri, "skill://notes/SKILL.md")
        self.assertIn("# Notes", self.final.request("resources/read", {"uri": uri})["contents"][0]["text"])
        self.assertEqual(self.final.request("resources/read", {
            "uri": "skill://notes/templates/a.md"})["contents"][0]["text"], "A")
        self.assertEqual(self.final.request("resources/read", {
            "uri": "skill://notes/data.bin"})["contents"][0]["blob"], "AAE=")
        hidden = self.final.request("resources/read", {"uri": "skill://hidden/SKILL.md"})
        self.assertIn("Not listed", hidden["contents"][0]["text"])

    # -- changing a running server --------------------------------------------------
    def test_add_and_remove_while_serving(self):
        client = self.running.client()

        def later(x: int) -> int:
            "Added later."
            return x * 2

        async def alater(ctx: Context) -> str:
            await asyncio.sleep(0)
            return (ctx.client_info or {}).get("name")

        client.listen()
        self.server.add_tool(later)
        self.server.add_tool(alater, name="later_async")
        client.wait_for("notifications/tools/list_changed")
        names = [t["name"] for t in client.request("tools/list")["tools"]]
        self.assertIn("later", names)
        self.assertEqual(client.text("later", {"x": 4}), "8")
        self.assertEqual(client.text("later_async"), "tests")
        self.assertEqual(client.text("echo", {"text": "still"}), "still")
        self.assertTrue(self.server.remove_tool("later"))
        self.assertFalse(self.server.remove_tool("later"))
        self.assertNotIn("later", [t["name"] for t in client.request("tools/list")["tools"]])
        with self.assertRaises(RpcError):
            client.call("later", {"x": 1})

        self.server.add_prompt(lambda topic: f"About {topic}", name="about",
                               arguments=[{"name": "topic", "required": True}])
        got = client.request("prompts/get", {"name": "about", "arguments": {"topic": "x"}})
        self.assertEqual(got["messages"][0]["content"]["text"], "About x")
        self.assertTrue(self.server.remove_prompt("about"))

        self.server.add_resource("test://later", lambda: {"n": 1}, name="later")
        read = client.request("resources/read", {"uri": "test://later"})["contents"][0]
        self.assertEqual(json.loads(read["text"]), {"n": 1})
        self.server.add_resource("test://later/{n}", lambda n: f"n={n}", name="later_n")
        self.assertEqual(client.request("resources/read", {"uri": "test://later/5"})["contents"][0]["text"], "n=5")
        self.assertTrue(self.server.remove_resource("test://later"))
        self.assertTrue(self.server.remove_resource("test://later/{n}"))
        with self.assertRaises(RpcError):
            client.request("resources/read", {"uri": "test://later"})

    def test_a_bad_addition_leaves_the_tables_in_step(self):
        with self.assertRaises(ValueError):
            self.server.add_tool(lambda: "x", name="bad name with spaces " * 20)
        self.server.add_tool(lambda: "fine", name="after_bad")
        self.assertEqual(self.session.text("after_bad"), "fine")
        self.server.remove_tool("after_bad")

    def test_server_notifications(self):
        client = self.running.client().listen()
        client.request("resources/subscribe", {"uri": "test://text"})
        self.assertTrue(self.server.notify_prompts_list_changed())
        self.assertTrue(self.server.notify_resource_updated("test://text"))
        self.assertTrue(self.server.log("info", "from outside a request", logger="main"))
        client.wait_for("notifications/prompts/list_changed")
        self.assertEqual(client.wait_for("notifications/resources/updated")["params"]["uri"], "test://text")
        self.assertEqual(client.wait_for("notifications/message")["params"]["data"], "from outside a request")
        with self.assertRaises(McpError):
            self.server.log("loud", "x")


class StaticServerTest(unittest.TestCase):
    def test_changes_need_dynamic(self):
        server = Server("static")
        server.add_tool(lambda: "a", name="a")
        server.add_tool(lambda: "b", name="b")
        self.assertTrue(server.remove_tool("b"))  # before start: plain bookkeeping
        self.assertFalse(server.notify_tools_list_changed())
        handle = server.start("http", port=0)
        try:
            client = Client(handle.port)
            self.assertEqual([t["name"] for t in client.request("tools/list")["tools"]], ["a"])
            with self.assertRaises(RuntimeError) as raised:
                server.add_tool(lambda: "c", name="c")
            self.assertIn("dynamic=True", str(raised.exception))
            self.assertEqual(len(server._tools), 1)
        finally:
            handle.stop()

    def test_sync_only_server_without_a_loop(self):
        server = Server("sync")

        @server.tool
        def ask(ctx: Context) -> str:
            return ctx.elicit("Name?", {"name": str})["content"]["name"]

        handle = server.start("http", port=0, sampling=True)
        try:
            client = Client(handle.port)
            client.on_request = lambda method, params: {"action": "accept", "content": {"name": "Bo"}}
            self.assertEqual(client.text("ask"), "Bo")
        finally:
            handle.stop()

    def test_protocol_versions_can_be_narrowed(self):
        server = Server("narrow")
        server.add_tool(lambda: "a", name="a")
        handle = server.start("http", port=0, protocol_versions=["2025-11-25"])
        try:
            self.assertEqual(Client(handle.port).text("a"), "a")
            response = Client(handle.port, "2026-07-28").raw("tools/list")
            self.assertIn("error", response)
        finally:
            handle.stop()

    def test_stdio_uses_the_two_way_transport_only_when_a_handler_asks(self):
        quiet, asks = Server("quiet"), Server("asks")

        @quiet.tool
        def sample(ctx: Context, values: list) -> str:  # a name is not a call
            return ctx.client_info and "x"

        @asks.prompt
        async def confirm(ctx: Context):
            return (await ctx.elicit("Sure?", {"ok": bool}))["action"]

        self.assertNotIn("stdioClientRequests", json.loads(quiet._spec({})[0]))
        self.assertFalse(json.loads(quiet._spec({}, True)[0])["stdioClientRequests"])
        self.assertTrue(json.loads(asks._spec({}, True)[0])["stdioClientRequests"])
        forced = Server("forced", stdio_client_requests=True)
        self.assertTrue(json.loads(forced._spec({}, True)[0])["stdioClientRequests"])

    def test_bad_options_fail_at_start(self):
        with self.assertRaises(ValueError):
            Server("x", logging_deprecated="soon").start("http", port=0)
        server = Server("x")
        server.add_tool(lambda: "a", name="a", task_support="sometimes")
        with self.assertRaises(ValueError):
            server.start("http", port=0)


class ShapeTest(unittest.TestCase):
    """The request builders, without a server."""

    def test_elicit_schema_forms(self):
        self.assertEqual(elicit_request("m")["params"], {
            "mode": "form", "message": "m", "requestedSchema": {"type": "object", "properties": {}}})
        fields = elicit_request("m", {"name": str, "age": {"type": "integer", "default": 3}})
        self.assertEqual(fields["params"]["requestedSchema"], {
            "type": "object",
            "properties": {"name": {"type": "string"}, "age": {"type": "integer", "default": 3}},
            "required": ["name"]})
        import dataclasses

        @dataclasses.dataclass
        class Form:
            name: str
            newsletter: bool = False

        self.assertEqual(elicit_request("m", Form)["params"]["requestedSchema"], {
            "type": "object",
            "properties": {"name": {"type": "string"}, "newsletter": {"type": "boolean", "default": False}},
            "required": ["name"]})
        raw = {"mode": "url", "message": "go", "url": "https://example.com"}
        self.assertIs(elicit_request(raw)["params"], raw)

    def test_sample_forms(self):
        self.assertEqual(sample_request("hi", max_tokens=7, system_prompt="s"), {
            "method": "sampling/createMessage",
            "params": {"messages": [{"role": "user", "content": {"type": "text", "text": "hi"}}],
                       "maxTokens": 7, "systemPrompt": "s"}})
        mixed = sample_request(["a", {"role": "assistant", "content": "b"}])["params"]["messages"]
        self.assertEqual([m["role"] for m in mixed], ["user", "assistant"])
        self.assertEqual(mixed[1]["content"], {"type": "text", "text": "b"})
        self.assertEqual(roots_request(), {"method": "roots/list", "params": {}})

    def test_input_required_value(self):
        result = InputRequired({"a": roots_request()}, b=roots_request(), request_state="tok")
        self.assertEqual(result.value, {
            "inputRequests": {"a": roots_request(), "b": roots_request()}, "requestState": "tok"})


STDIO_SERVER = '''
import asyncio
from tower_mcp import Server, Context, InputRequired, roots_request
server = Server("stdio-tests", "1.0")

@server.tool
def echo(text: str) -> str:
    return text

@server.tool
async def later(ctx: Context) -> str:
    await ctx.info("working")
    await asyncio.sleep(0.01)
    return (ctx.client_info or {}).get("name")

@server.tool
def ask(ctx: Context) -> str:
    return ctx.elicit("Name?", {"name": str})["content"]["name"]

server.run("stdio")
'''


class StdioTest(unittest.TestCase):
    def test_stdio_transport(self):
        process = subprocess.Popen(
            [sys.executable, "-c", STDIO_SERVER], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.PIPE, text=True)
        notifications = []

        def send(message):
            process.stdin.write(json.dumps(message) + "\n")
            process.stdin.flush()

        def receive(request_id):
            while True:
                line = process.stdout.readline()
                self.assertTrue(line, "the server closed stdout")
                message = json.loads(line)
                if "method" in message and "id" in message:
                    send({"jsonrpc": "2.0", "id": message["id"],
                          "result": {"action": "accept", "content": {"name": "Cy"}}})
                elif "method" in message:
                    notifications.append(message["method"])
                elif message.get("id") == request_id:
                    return message

        try:
            send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2025-11-25", "capabilities": {"elicitation": {}},
                "clientInfo": {"name": "pipe", "version": "1"}}})
            self.assertEqual(receive(1)["result"]["serverInfo"], {"name": "stdio-tests", "version": "1.0"})
            send({"jsonrpc": "2.0", "method": "notifications/initialized"})
            send({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
                  "params": {"name": "echo", "arguments": {"text": "over a pipe"}}})
            self.assertEqual(receive(2)["result"]["content"][0]["text"], "over a pipe")
            send({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "later", "arguments": {}}})
            self.assertEqual(receive(3)["result"]["content"][0]["text"], "pipe")
            self.assertIn("notifications/message", notifications)
            send({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "ask", "arguments": {}}})
            self.assertEqual(receive(4)["result"]["content"][0]["text"], "Cy")
            process.stdin.close()
            self.assertEqual(process.wait(10), 0, process.stderr.read())
        finally:
            if process.poll() is None:
                process.kill()
            process.stdout.close()
            process.stderr.close()


class ImportTest(unittest.TestCase):
    def test_import_stays_light(self):
        code = ("import sys, tower_mcp; "
                "print([m for m in ('asyncio', 'typing', 'inspect', 'json', 'pydantic', 'base64', "
                "'dataclasses') if m in sys.modules])")
        loaded = subprocess.run([sys.executable, "-S", "-c", code], capture_output=True, text=True,
                                env={**os.environ, "PYTHONPATH": os.pathsep.join(tower_mcp.__path__[0:1] + [
                                    os.path.dirname(tower_mcp.__path__[0])])})
        self.assertEqual(loaded.stdout.strip(), "[]", loaded.stderr)


if __name__ == "__main__":
    unittest.main()
