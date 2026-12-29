# Proposed engine changes

Changes to `crates/` that the bindings would benefit from. Nothing here has been
applied: the bindings never modify the engine. Each entry says what was seen,
how the bindings work around it, and the exact change proposed.

## BidirectionalStdioTransport: treat the handshake as an ordering barrier (from `py-conformance`)

**Seen.** `StdioTransport` holds its read loop for `initialize` and
`notifications/initialized` (`is_ordering_barrier`, `transport/stdio.rs`), so
input that is written in one go is served in order:

```
printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize",...}' \
  '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/call",...}' | server
```

`BidirectionalStdioTransport::run_with_streams` dispatches every request on a
spawned task as it is read and has no such barrier. With the same input the
request behind `initialize` races it and is answered
`-32600 Session not initialized. Only 'initialize' ...` (3 runs of 3 with a
10 ms and a 100 ms tool; `StdioTransport` served all 3 of 3).

**Workaround in the bindings.** `ServerSpec.stdioClientRequests` picks the
bidirectional transport only when asked; the Python package asks when a handler
uses `ctx.elicit`, `ctx.sample` or `ctx.list_roots`. A server that needs
client requests over stdio therefore still has the race for pipelined input.

**Proposed change.** In `BidirectionalStdioTransport::run_with_streams`, apply
the same rule as `StdioTransport`: when `is_ordering_barrier(line)` is true,
await that frame's dispatch (and write its response) before reading the next
frame, instead of `in_flight.spawn(...)`. No API change.

## Let a tool handler fail with a JSON-RPC error (from `py-conformance`)

**Seen.** `ToolCatchError` and `MrtrToolCatchError` (`tool/service.rs`) turn
every `Err` of a tool handler into `CallToolResult::error(err.to_string())`.
A binding handler that raises `McpError(-32001, "custom", data)` from a tool
therefore produces `isError: true` with the text
`JSON-RPC error: custom (code -32001): {...}`; the same exception from a
resource or prompt handler is the JSON-RPC error itself. Not needed for the
conformance suite (all scenarios pass). It matters for codes the spec defines
as protocol errors of `tools/call`, such as `-32042`
(URL elicitation required, 2025-11-25).

**Proposed change.** In both catch-error services, pass `Error::JsonRpc(_)`
through as the request's JSON-RPC error and keep converting every other error
to `isError`; or add a `ToolBuilder` opt-in (`.propagate_jsonrpc_errors()`)
if the current mapping must stay the default.
