"""MCP conformance server, written against the public ``tower_mcp`` API only.

It mirrors ``examples/conformance-server`` (the Rust reference) tool for tool,
resource for resource and prompt for prompt, so the official conformance suite
can be run through the Python package::

    python server.py                 # streamable HTTP on 127.0.0.1:3001/mcp
    python server.py --port 3101
    python server.py --transport stdio

``run.sh`` next to this file starts it and runs every suite version.
"""

import argparse
import asyncio
import time

from tower_mcp import (
    Audio,
    Context,
    Image,
    InputRequired,
    McpError,
    Server,
    ToolError,
    elicit_request,
    roots_request,
    sample_request,
)

# 1x1 red PNG.
RED_PIXEL_PNG = bytes([
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
    0x00, 0x00, 0x03, 0x00, 0x01, 0x36, 0x28, 0x19, 0x00, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
    0x44, 0xAE, 0x42, 0x60, 0x82,
])

# Minimal WAV: 8 kHz, 8-bit, mono, one sample of silence.
MINIMAL_WAV = bytes([
    0x52, 0x49, 0x46, 0x46, 0x25, 0x00, 0x00, 0x00, 0x57, 0x41, 0x56, 0x45, 0x66, 0x6D, 0x74, 0x20,
    0x10, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x40, 0x1F, 0x00, 0x00, 0x40, 0x1F, 0x00, 0x00,
    0x01, 0x00, 0x08, 0x00, 0x64, 0x61, 0x74, 0x61, 0x01, 0x00, 0x00, 0x00, 0x80,
])

EMBEDDED = {
    "type": "resource",
    "resource": {
        "uri": "test://embedded-resource",
        "mimeType": "text/plain",
        "text": "Embedded resource content",
    },
}

server = Server(
    "conformance-server",
    "0.1.0",
    instructions=(
        "MCP conformance test server implementing all spec features. "
        "This server passes all official MCP server conformance checks and "
        "demonstrates tools, resources, prompts, progress notifications, "
        "logging, sampling, and elicitation."
    ),
    # SEP-2549: a 60-second TTL hint on list and read responses.
    list_ttl_ms=60_000,
    read_ttl_ms=60_000,
    # SEP-2577: logging is deprecated since the 2026-07-28 protocol.
    logging_deprecated={
        "since": "2026-07-28",
        "message": "Logging notifications are deprecated; use structured tool output instead.",
    },
    # Signs the requestState of the input-required fixtures.
    request_state_key="tower-mcp-conformance-state-key-2026-07-28",
    request_state_ttl_secs=300,
    # Skills extension: also serve resources/directory/read.
    skills_directory_read=True,
)


# ---------------------------------------------------------------------------
# Tools: content types
# ---------------------------------------------------------------------------


@server.tool(description="Returns simple text content")
def test_simple_text() -> str:
    return "This is a simple text response for testing."


@server.tool(description="Returns image content (1x1 red PNG)")
def test_image_content():
    return Image(RED_PIXEL_PNG, "image/png")


@server.tool(description="Returns audio content (minimal WAV)")
def test_audio_content():
    return Audio(MINIMAL_WAV, "audio/wav")


@server.tool(description="Returns an embedded resource")
def test_embedded_resource():
    return EMBEDDED


@server.tool(description="Returns multiple content types (text + image + resource)")
def test_multiple_content_types():
    return ["This is text content", Image(RED_PIXEL_PNG, "image/png"), EMBEDDED]


@server.tool(description="Returns an error result")
def test_error_handling():
    raise ToolError("This is an error response")


# ---------------------------------------------------------------------------
# Tools: logging and progress
# ---------------------------------------------------------------------------


@server.tool(description="Sends log notifications then returns text")
def test_tool_with_logging(ctx: Context) -> str:
    # A plain function: it runs on an engine thread, so sleeping is fine.
    ctx.info("Tool execution started", logger="conformance")
    time.sleep(0.05)
    ctx.info("Tool processing data", logger="conformance")
    time.sleep(0.05)
    ctx.info("Tool execution completed", logger="conformance")
    return "Logging complete"


@server.tool(description="Sends progress notifications (0/50/100) then returns text")
async def test_tool_with_progress(ctx: Context) -> str:
    await ctx.progress(0, 100, "Starting")
    await asyncio.sleep(0.05)
    await ctx.progress(50, 100, "Halfway")
    await asyncio.sleep(0.05)
    await ctx.progress(100, 100, "Complete")
    # Let the last notification reach the stream before the result does.
    await asyncio.sleep(0.1)
    return "Progress complete"


# ---------------------------------------------------------------------------
# Tools: sampling and elicitation (2025 sessions)
# ---------------------------------------------------------------------------


@server.tool(description="Requests LLM sampling via context and returns the response")
async def test_sampling(ctx: Context, prompt: str = "") -> str:
    # The suite sends `prompt`; like the Rust reference this fixture asks a
    # fixed question.
    if not ctx.can_sample:
        raise ToolError("Sampling not available")
    try:
        result = await ctx.sample("Test sampling request", max_tokens=100)
    except Exception as error:
        raise ToolError(f"Sampling failed: {error}")
    content = result.get("content")
    first = content[0] if isinstance(content, list) and content else content
    if not first:
        return "No content"
    return first["text"] if first.get("type") == "text" else repr(first)


@server.tool(description="Requests elicitation via context and returns the response")
def test_elicitation(ctx: Context, message: str = "") -> str:
    # The suite sends `message`; like the Rust reference this fixture asks a
    # fixed question. A plain function may wait for the client too: the call
    # blocks this engine thread until the answer arrives.
    if not ctx.can_elicit:
        raise ToolError("Elicitation not available")
    try:
        result = ctx.elicit(
            "Please provide test input",
            {
                "type": "object",
                "properties": {"test_field": {"type": "string", "description": "A test field"}},
                "required": ["test_field"],
            },
        )
    except Exception as error:
        raise ToolError(f"Elicitation failed: {error}")
    return f"action={result['action']} content={result.get('content')}"


@server.tool(description="Requests elicitation with default values for all primitive types")
async def test_elicitation_sep1034_defaults(ctx: Context) -> str:
    if not ctx.can_elicit:
        raise ToolError("Elicitation not available")
    schema = {
        "type": "object",
        "properties": {
            "name": {"type": "string", "description": "Name", "default": "John Doe"},
            "age": {"type": "integer", "description": "Age", "default": 30},
            "score": {"type": "number", "description": "Score", "default": 95.5},
            "status": {
                "type": "string",
                "description": "Status",
                "enum": ["active", "inactive", "pending"],
                "default": "active",
            },
            "verified": {"type": "boolean", "description": "Verified", "default": True},
        },
        "required": ["name"],
    }
    try:
        result = await ctx.elicit("Please provide details with defaults", schema)
    except Exception as error:
        raise ToolError(f"Elicitation failed: {error}")
    return f"Elicitation completed: action={result['action']}, content={result.get('content')}"


def _titled(pairs):
    return [{"const": value, "title": title} for value, title in pairs]


SEP1330_ENUMS = {
    "type": "object",
    "properties": {
        # 1. Untitled single-select
        "untitledSingle": {"type": "string", "enum": ["option1", "option2", "option3"]},
        # 2. Titled single-select
        "titledSingle": {
            "type": "string",
            "oneOf": _titled([("value1", "First Option"), ("value2", "Second Option"),
                              ("value3", "Third Option")]),
        },
        # 3. Legacy titled (deprecated)
        "legacyEnum": {
            "type": "string",
            "enum": ["opt1", "opt2", "opt3"],
            "enumNames": ["Option One", "Option Two", "Option Three"],
        },
        # 4. Untitled multi-select
        "untitledMulti": {
            "type": "array",
            "items": {"type": "string", "enum": ["option1", "option2", "option3"]},
        },
        # 5. Titled multi-select
        "titledMulti": {
            "type": "array",
            "items": {"anyOf": _titled([("value1", "First Choice"), ("value2", "Second Choice"),
                                        ("value3", "Third Choice")])},
        },
    },
}


@server.tool(description="Requests elicitation with enum schemas -- all 5 SEP-1330 variants")
async def test_elicitation_sep1330_enums(ctx: Context) -> str:
    if not ctx.can_elicit:
        raise ToolError("Elicitation not available")
    try:
        result = await ctx.elicit("Please select from enum options", SEP1330_ENUMS)
    except Exception as error:
        raise ToolError(f"Elicitation failed: {error}")
    return f"Elicitation completed: action={result['action']}, content={result.get('content')}"


# ---------------------------------------------------------------------------
# Tools: 2026-07-28 fixtures
# ---------------------------------------------------------------------------


@server.tool(description=(
    "Reflects per-request _meta from the request context. "
    "Returns protocol_version and client_info.name when a 2026-07-28 "
    "_meta block is present, or \"no meta\" when absent. "
    "Exercises SEP-2575 per-request metadata threading (#870)."
))
def test_per_request_meta(ctx: Context) -> str:
    meta = ctx.per_request_meta
    if meta is None:
        return "no meta"
    version = meta.get("io.modelcontextprotocol/protocolVersion", "unknown")
    client = (meta.get("io.modelcontextprotocol/clientInfo") or {}).get("name", "unknown")
    return f"protocol_version={version} client_name={client}"


# A stable-protocol fixture that opts in to task execution: one such tool makes
# the server advertise task support to 2025 clients.
@server.tool(
    description=(
        "A tool that supports async task execution (SEP-2663 tasks extension). "
        "The server advertises this partial implementation only on the "
        "stable protocol path."
    ),
    task_support="optional",
)
def test_create_task() -> str:
    return "task support available"


# The suite checks that this schema comes back from tools/list unmodified.
@server.tool(
    description="Tool with JSON Schema 2020-12 features",
    input_schema={
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "$defs": {
            "address": {
                "$anchor": "address",
                "type": "object",
                "properties": {"street": {"type": "string"}, "city": {"type": "string"}},
            }
        },
        "properties": {"name": {"type": "string"}, "address": {"$ref": "#/$defs/address"}},
        "allOf": [{"anyOf": [{"required": ["name"]}, {"required": ["address"]}]}],
        "if": {"required": ["address"]},
        "then": {"properties": {"address": {"required": ["street"]}}},
        "else": {"required": ["name"]},
        "additionalProperties": False,
    },
)
def json_schema_2020_12_tool(name: str = "world", address: dict = None) -> str:
    return f"Hello, {name}!"


# SEP-2243: `x-mcp-header` promotes `value` to an `Mcp-Param-Value` HTTP
# header, which the engine checks against the body.
@server.tool(
    description="Validates SEP-2243 custom parameter headers",
    input_schema={
        "type": "object",
        "properties": {"value": {"type": "string", "x-mcp-header": "Value"}},
        "required": ["value"],
    },
)
def test_custom_header(value: str) -> str:
    return value


@server.tool(
    description="Requires the caller to advertise the sampling capability",
    requires={"sampling": {}},
)
def test_missing_capability() -> str:
    return "sampling capability present"


@server.tool(description="Emits a log notification when the request authorizes logging")
def test_logging_tool(ctx: Context) -> str:
    ctx.info("Diagnostic log message", logger="conformance")
    return "Logging diagnostic complete"


@server.tool(description="Verifies legacy in-flight elicitation is disabled on final response streams")
def test_streaming_elicitation(ctx: Context) -> str:
    if ctx.can_elicit:
        raise ToolError("Legacy independent elicitation must not be available")
    return "No independent elicitation request emitted"


@server.tool(description="Emits a tools/list_changed notification")
def test_trigger_tool_change(ctx: Context) -> str:
    if not ctx.notify_tools_list_changed():
        raise ToolError("Notification channel unavailable")
    return "Tool change emitted"


@server.tool(description="Emits a prompts/list_changed notification")
def test_trigger_prompt_change(ctx: Context) -> str:
    if not ctx.notify_prompts_list_changed():
        raise ToolError("Notification channel unavailable")
    return "Prompt change emitted"


# ---------------------------------------------------------------------------
# Tools: input-required results (SEP-2322 multi-round-trip requests)
# ---------------------------------------------------------------------------


def _ask(message, field, kind="string"):
    return elicit_request(
        message, {"type": "object", "properties": {field: {"type": kind}}, "required": [field]})


def _state(ctx, flow, rounds=(1,)):
    """The verified state of this retry; it must belong to `flow`."""
    state = ctx.decode_state()
    if state is None:
        raise McpError(-32602, "requestState is required")
    if state.get("flow") != flow or state.get("round") not in rounds:
        raise McpError(-32602, "requestState belongs to another flow")
    return state


@server.tool(mrtr=True, description="SEP-2322 elicitation continuation fixture")
def test_input_required_result_elicitation(ctx: Context):
    if "user_name" in (ctx.input_responses or {}):
        return "Hello, Alice!"
    return InputRequired(user_name=_ask("What is your name?", "name"))


@server.tool(mrtr=True, description="SEP-2322 sampling continuation fixture")
async def test_input_required_result_sampling(ctx: Context):
    if "capital_question" in (ctx.input_responses or {}):
        return "The capital of France is Paris."
    return InputRequired(
        capital_question=sample_request("What is the capital of France?", max_tokens=100))


@server.tool(mrtr=True, description="SEP-2322 roots continuation fixture")
def test_input_required_result_list_roots(ctx: Context):
    if "client_roots" in (ctx.input_responses or {}):
        return "Received client roots"
    return InputRequired(client_roots=roots_request())


@server.tool(mrtr=True, description="SEP-2322 integrity-protected requestState fixture")
def test_input_required_result_request_state(ctx: Context):
    if "confirm" in (ctx.input_responses or {}):
        _state(ctx, "request-state")
        return "state-ok"
    return ctx.input_required(
        confirm=_ask("Please confirm", "ok", "boolean"),
        state={"flow": "request-state", "round": 1},
    )


@server.tool(mrtr=True, description="SEP-2322 heterogeneous inputRequests fixture")
def test_input_required_result_multiple_inputs(ctx: Context):
    responses = ctx.input_responses or {}
    if all(key in responses for key in ("user_name", "greeting", "client_roots")):
        _state(ctx, "multiple-inputs")
        return "All input received"
    return ctx.input_required(
        user_name=_ask("What is your name?", "name"),
        greeting=sample_request("Generate a greeting", max_tokens=50),
        client_roots=roots_request(),
        state={"flow": "multiple-inputs", "round": 1},
    )


@server.tool(mrtr=True, description="SEP-2322 evolving multi-round continuation fixture")
async def test_input_required_result_multi_round(ctx: Context):
    state = ctx.decode_state()
    responses = ctx.input_responses or {}
    if state is None:
        return ctx.input_required(
            step1=_ask("Step 1: What is your name?", "name"),
            state={"flow": "multi-round", "round": 1},
        )
    if state.get("flow") != "multi-round" or state.get("round") not in (1, 2):
        raise McpError(-32602, "requestState belongs to another flow or round")
    if state["round"] == 1:
        if "step1" not in responses:
            raise McpError(-32602, "step1 response is required")
        return ctx.input_required(
            step2=_ask("Step 2: What is your favorite color?", "color"),
            state={"flow": "multi-round", "round": 2},
        )
    if "step2" not in responses:
        raise McpError(-32602, "step2 response is required")
    return "Multi-round input complete"


@server.tool(mrtr=True, description="SEP-2322 tampered requestState rejection fixture")
def test_input_required_result_tampered_state(ctx: Context):
    # decode_state raises invalid-params when the token was altered.
    if ctx.decode_state() is None:
        return ctx.input_required(
            confirm=_ask("Please confirm", "ok", "boolean"),
            state={"flow": "tampered-state", "round": 1},
        )
    _state(ctx, "tampered-state")
    return "State validated"


@server.tool(mrtr=True, description="SEP-2322 per-request capability filtering fixture")
def test_input_required_result_capabilities():
    return InputRequired(
        sampling_only=sample_request("Generate a capability-safe response", max_tokens=50))


# ---------------------------------------------------------------------------
# Resources
# ---------------------------------------------------------------------------


@server.resource(
    "test://static-text",
    name="Static Text Resource",
    description="A static text resource for conformance testing",
    mime_type="text/plain",
)
def static_text() -> str:
    return "This is static text content"


@server.resource(
    "test://static-binary",
    name="Static Binary Resource",
    description="A static binary resource (1x1 PNG) for conformance testing",
    mime_type="image/png",
)
def static_binary() -> bytes:
    return RED_PIXEL_PNG


@server.resource(
    "test://embedded-resource",
    name="Embedded Resource",
    description="A text resource referenced by the embedded resource tool",
    mime_type="text/plain",
)
def embedded_resource() -> str:
    return "Embedded resource content"


@server.resource(
    "test://watched-resource",
    name="Watched Resource",
    description="A resource that can be subscribed to for updates",
    mime_type="text/plain",
)
def watched_resource() -> str:
    return "Watched resource content"


@server.resource(
    "test://template/{id}/data",
    name="Template Resource",
    description="A parameterized resource template for conformance testing",
    mime_type="text/plain",
)
def template_resource(id: str) -> str:
    return f"Template data for id: {id}"


# ---------------------------------------------------------------------------
# Prompts
# ---------------------------------------------------------------------------


def _prompt(description, content):
    return {"description": description, "messages": [{"role": "user", "content": content}]}


@server.prompt(description="A simple prompt with no arguments")
def test_simple_prompt():
    return _prompt("A simple test prompt", "This is a simple prompt message")


@server.prompt(
    description="A prompt that accepts arguments",
    arguments=[
        {"name": "arg1", "description": "First argument", "required": True},
        {"name": "arg2", "description": "Second argument", "required": True},
    ],
)
def test_prompt_with_arguments(arg1: str = "", arg2: str = ""):
    return _prompt("A prompt with arguments", f"arg1: {arg1}, arg2: {arg2}")


@server.prompt(
    description="A prompt that embeds a resource",
    arguments=[{"name": "resourceUri", "description": "URI of the resource to embed", "required": True}],
)
def test_prompt_with_embedded_resource(resourceUri: str = "test://embedded-resource"):
    return _prompt(
        "A prompt with an embedded resource",
        {
            "type": "resource",
            "resource": {"uri": resourceUri, "mimeType": "text/plain", "text": "Embedded resource content"},
        },
    )


@server.prompt(description="A prompt that includes an image")
def test_prompt_with_image():
    return _prompt("A prompt with an image", Image(RED_PIXEL_PNG, "image/png"))


@server.prompt(description="SEP-2322 non-tool continuation fixture")
def test_input_required_result_prompt(ctx: Context):
    if "user_context" in (ctx.input_responses or {}):
        return _prompt("Prompt using client-provided context", "Use the supplied test context")
    return InputRequired(user_context=elicit_request(
        "What context should the prompt use?",
        {
            "type": "object",
            "properties": {"context": {"type": "string", "description": "Context for the prompt"}},
            "required": ["context"],
        },
    ))


EXERCISE = """Please exercise all features of this MCP conformance server to verify it's working correctly.

## Tools to test:

1. **echo** - Echo back a message
2. **add** - Add two numbers together
3. **longRunningOperation** - Test progress notifications (watch for progress updates)
4. **sampleLLM** - Test sampling (makes a request back to you)
5. **getTinyImage** - Returns a small PNG image

## Resources to read:

1. **test://static/resource** - A static test resource
2. **test://static/resource/binary** - A binary resource

## Resource templates to try:

1. **test://dynamic/resource/{id}** - Try with different IDs like "hello" or "123"

## Prompts to get:

1. **test_simple_prompt** - A simple prompt with no arguments
2. **test_prompt_with_arguments** - Needs arg1 and arg2
3. **test_prompt_with_embedded_resource** - Embeds a resource
4. **test_prompt_with_image** - Contains an image

After testing each feature, summarize what worked and any issues found."""


@server.prompt(description="Exercise all MCP features to verify the server works correctly")
def exercise_conformance():
    return _prompt("Guide for exercising all MCP conformance server features", EXERCISE)


# ---------------------------------------------------------------------------
# Completion and skills
# ---------------------------------------------------------------------------


# Registering a handler is what declares the `completions` capability; the
# suite accepts an empty list of suggestions.
@server.completion
def complete(params):
    return []


# Skills extension (SEP-2640): a skill with supporting files and a nested
# directory, a skill under an organizational prefix, and one that is served
# but not listed.
server.skill(
    "pdf-processing",
    """---
name: pdf-processing
description: Extract, fill, and assemble PDF documents
license: Apache-2.0
metadata:
  author: conformance-server
---

# PDF processing

Choose the matching template from `templates/`, then follow
`references/FORMS.md` to fill it in.
""",
    files={
        "references/FORMS.md": "# Forms\n\nFill every field.\n",
        "templates/invoice.md": "# Invoice\n\nCustomer:\nAmount:\n",
        "templates/purchase-order.md": "# Purchase order\n\nSupplier:\nItems:\n",
        "templates/regional/eu-invoice.md": "# EU invoice\n\nVAT:\n",
    },
)
server.skill(
    "acme/billing/refunds",
    """---
name: refunds
description: Process customer refund requests per company policy
---

# Refunds

Use `examples/email.md` as the reply template.
""",
    files={"examples/email.md": "Dear customer,\n\nYour refund is on its way.\n"},
)
server.skill(
    "acme/billing/chargebacks",
    """---
name: chargebacks
description: Respond to card chargebacks
---

# Chargebacks

This skill is served by skills/get but left out of skills/list.
""",
    listed=False,
)


def main():
    parser = argparse.ArgumentParser(description="MCP conformance server on the tower_mcp Python package")
    parser.add_argument("--transport", default="http", choices=["http", "stdio"])
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=3001)
    args = parser.parse_args()
    if args.transport == "stdio":
        server.run("stdio")
    else:
        # sampling=True lets handlers send sampling and elicitation requests
        # to the client over HTTP.
        server.run("http", host=args.host, port=args.port, path="/mcp", sampling=True)


if __name__ == "__main__":
    main()
