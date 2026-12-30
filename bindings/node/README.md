# @tower-mcp/server

MCP servers in JavaScript and TypeScript on the [tower-mcp](https://github.com/joshrotenberg/tower-mcp)
Rust engine. The engine owns the socket, the protocol, JSON, sessions,
streaming and auth. Your code is the tool, resource and prompt handlers.

> The package name is a working name and nothing is published yet.

```js
import { Server } from '@tower-mcp/server'

const server = new Server({ name: 'demo', version: '1.0.0' })

server.tool('echo', {
  description: 'Echo the text back.',
  inputSchema: { type: 'object', properties: { text: { type: 'string' } }, required: ['text'] }
}, ({ text }) => text)

const { port } = await server.listen({ port: 8000 })   // streamable HTTP on 127.0.0.1:8000/mcp
// await server.listen({ transport: 'stdio' })
```

Node 18 or later. No dependencies. `zod` is an optional peer: it is loaded
only if you register a handler with a zod schema.

## Coming from `@modelcontextprotocol/sdk`

Change the imports. Every module path of the SDK has the same path here:

```diff
-import { McpServer, ResourceTemplate } from '@modelcontextprotocol/sdk/server/mcp.js'
-import { StdioServerTransport } from '@modelcontextprotocol/sdk/server/stdio.js'
-import { CallToolRequestSchema, McpError, ErrorCode } from '@modelcontextprotocol/sdk/types.js'
+import { McpServer, ResourceTemplate } from '@tower-mcp/server/sdk/server/mcp.js'
+import { StdioServerTransport } from '@tower-mcp/server/sdk/server/stdio.js'
+import { CallToolRequestSchema, McpError, ErrorCode } from '@tower-mcp/server/sdk/types.js'
 import { z } from 'zod'

 const server = new McpServer({ name: 'demo', version: '1.0.0' })
 server.registerTool('add', { inputSchema: { a: z.number(), b: z.number() } },
   async ({ a, b }) => ({ content: [{ type: 'text', text: String(a + b) }] }))
 await server.connect(new StdioServerTransport())
```

For SDK 2.x, `@modelcontextprotocol/server` becomes `@tower-mcp/server/v2`,
`@modelcontextprotocol/server/stdio` becomes `@tower-mcp/server/v2/stdio` and
`@modelcontextprotocol/node` becomes `@tower-mcp/server/v2/node`.

These modules are the SDK's server API written on the engine: `McpServer`
(`registerTool` / `registerResource` / `registerPrompt`, and in 1.x `tool()` /
`resource()` / `prompt()`), the low-level `Server` with
`setRequestHandler(ListToolsRequestSchema, ...)`, `ResourceTemplate`,
`UriTemplate`, `completable`, `McpError` / `ProtocolError`, the request
schemas (as names for their methods), and the transports. Lists, results and
errors come out as the SDK produces them: registration order, the SDK's JSON
Schema for zod 3 and zod 4 schemas, `isError` results for tool failures (and a
JSON-RPC error for an unknown tool in 2.x), `MCP error -32602: ...` texts,
`structuredContent`, `_meta`, annotations and titles. A recorded session of the
SDK replays against the port; `test/port-sample` is such a port, checked with
`python3 bindings/ports/replay/replay.py check-port bindings/node/test/port-sample`.

What differs:

- HTTP. The engine listens itself, so the Express (or other) app, the session
  map and `transport.handleRequest(req, res)` go away:
  `await server.connect(new StreamableHTTPServerTransport({ port: 3000, path: '/mcp' }))`.
  The object also takes the engine's HTTP options (`auth`, `allowedOrigins`, ...).
- `ping`, `logging/setLevel` and cancellation are answered by the engine;
  handlers set for them are not called. `resources/subscribe` and
  `resources/unsubscribe` are answered by the engine too, unless the server
  sets its own handlers: then those keep the subscriptions, and over stdio
  `sendResourceUpdated` reaches the client for any URI. The engine
  also does the `initialize` handshake; a handler set for
  `InitializeRequestSchema` is then called and what it returns is the answer.
  `setNotificationHandler` handlers are not called, except
  `notifications/initialized` (and `oninitialized`), which run when the
  notification arrives over stdio, and over HTTP when the first request after
  the handshake arrives, before it is served.
- `supportedProtocolVersions` (a `Server` option) decides the version in the
  `initialize` answer as in the SDK. A version the engine does not speak
  (`2024-11-05`) is only written into that answer.
- A subclass of `StdioServerTransport` connects like the class itself. What it
  writes to `process.stdout` goes to the same pipe as the engine's answers.
- `server.createMessage()`, `elicitInput()`, `listRoots()` and notifications
  work inside handlers and, once a request has been received, outside them.
- The `resources` capability is written as `{ subscribe: false, listChanged }`.
- 2.x multi-round-trip tools (`inputRequired`, `inputResponse`,
  `acceptedContent`, `createRequestStateCodec`, the `requestState.verify`
  option) are served the way the SDK serves a client before 2026-07-28: the
  server sends the embedded `elicitation/create`, `sampling/createMessage` or
  `roots/list` itself and calls the handler again with the answers. A
  `serveStdio` factory is always given `era: 'legacy'`.
- 2.x `fromJsonSchema(schema)` validates with a small validator of the common
  keywords, not Ajv, and refuses a schema with a keyword it does not
  implement (`$ref`, `patternProperties`, `if`, ...). `format` is not checked.
- 2.x `createMcpHandler`, `toNodeHandler`, `createMcpExpressApp` and
  `localhostOriginValidation` are names only, so a module that imports them
  for its HTTP mode still loads; calling one says what to use instead.
- Not there: experimental tasks, the client half of the SDK, OAuth routers
  (`listen({ auth })` replaces the resource-server part), `InMemoryTransport`.

The main export has its own, shorter API (`Server`, below). Its `McpServer`
takes the same registrations and SDK 1.x defaults but keeps the registrations
in the engine (paginated lists, the engine's own lookup and validation), so
its lists change only through `dynamic: true`. Use the `/sdk` modules to port.

### What a handler returns is sent as the SDK sends it

The SDK-shaped surfaces (`./sdk`, `./v2`) do not check what a handler returns any more than the SDK
does. SDK 1.0 to 1.23 checks nothing: a text block without `text`, an extra member, a `contents`
entry with no `uri` all go out as returned. SDK 1.24 and later, and 2.x, check the result of
`tools/call` only (unknown members of a content block are dropped, a block that does not fit is
answered with -32602 `Invalid tools/call result: ...`); lists, `resources/read` and `prompts/get`
are still sent as returned. A low-level `Server` follows the later rule unless its
`supportedProtocolVersions` option names a list without `2025-11-25` (what a port of a server on an
old SDK sets); `new Server(info, { toolResultValidation: false })` (or `true`) says it outright.

## Tools

```js
server.tool(name, { title, description, inputSchema, outputSchema, annotations, _meta }, (args, ctx) => result)
```

`inputSchema` and `outputSchema` are JSON Schema objects, zod object schemas or
zod raw shapes. With JSON Schema the engine validates arguments before your
handler runs; with zod, zod does, and the handler gets zod's parsed values.

A handler may be sync or async and may return:

| Return | Result |
|---|---|
| a string | one text block |
| `{ content: [...] }` (a full `CallToolResult`) | passed through |
| a content block, or an array of blocks and strings | `content` |
| any other object | `structuredContent`, plus the same JSON as text |
| `undefined` / `null` | empty content |
| a number, boolean or array | its JSON as text |

Errors: a thrown `Error` (or `ToolError`) becomes a result with `isError: true`
and the message as text. An error with an integer `code` (for example
`McpError`) becomes a JSON-RPC error with that code, message and `data`, in
every kind of handler. (`McpServer` follows the official SDK instead: every
throw from a tool is an `isError` result.)

## Resources and prompts

```js
server.resource('config://app', { name: 'config', mimeType: 'application/json' }, (uri, ctx) => ({ debug: false }))
server.resource('users://{id}/profile', { name: 'profile' }, (uri, { id }, ctx) => `profile of ${id}`)

server.prompt('review', {
  description: 'Ask for a code review.',
  arguments: [{ name: 'code', required: true }, { name: 'style' }]
}, ({ code, style = 'terse' }, ctx) => `Review this code in a ${style} style:\n${code}`)
```

A resource handler returns a string (text), a `Uint8Array` (blob), a full
`{ contents: [...] }`, or any JSON value. A prompt handler returns a string (one
user message), messages, or a full `{ messages: [...] }`.

## The context

The last argument of every handler:

| | |
|---|---|
| `ctx.progress(progress, total?, message?)` | `notifications/progress`, if the client asked |
| `ctx.log(level, data, logger?)`, `ctx.info(...)`, `ctx.warning(...)`, ... | `notifications/message` |
| `await ctx.sample(params)` | `sampling/createMessage` |
| `await ctx.elicit(params)` | `elicitation/create` |
| `await ctx.listRoots()` | `roots/list` |
| `await ctx.request(method, params)` | any request to the client |
| `ctx.signal`, `ctx.isCancelled()` | aborts when the client cancels or disconnects |
| `ctx.clientInfo`, `ctx.requestId`, `ctx.requestMeta`, `ctx.progressToken` | about the request |
| `ctx.inputResponses`, `ctx.requestState`, `ctx.encodeState(v)`, `ctx.decodeState()` | multi-round-trip requests (2026-07-28); see `InputRequired` and `mrtr: true` |

Over streamable HTTP, what a call reports (progress, logs) is written on that call's own response, which
becomes SSE with the result as its last event, as the official SDK does it; a call that reports nothing is
answered with plain JSON. Whole numbers are written without a fraction there (`"progress":5`). A client that
does not accept `text/event-stream` gets JSON and finds the notifications on the session's GET stream;
`listen({ postNotifications: false })` does that for every client.

`ctx.auth` is who the transport authenticated (`listen({ auth })`, see
`bindings/core/AUTH.md`), `ctx.clientCapabilities` what the client declared.

Requests to the client need a transport that can carry them. Over stdio they
work (pass `stdioClientRequests: false` to the constructor for the engine's
strictly one-at-a-time stdio transport instead). On the default one handlers
run concurrently and start in the order their requests were read, as in the official SDK
(`stdioOrderedDispatch: false` turns the ordering off). Over HTTP pass
`listen({ sampling: true })`; `McpServer` does by default.

## Multi-round-trip tools and skills

A tool registered with `mrtr: true` may ask the client for input and be called
again with the answers (protocol 2026-07-28):

```js
import { elicitRequest } from '@tower-mcp/server'

server.tool('confirm', { description: 'Asks first.', mrtr: true }, (args, ctx) => {
  const answer = ctx.inputResponses && ctx.inputResponses.ok
  if (!answer) return ctx.inputRequired({ ok: elicitRequest('Go ahead?', { type: 'object', properties: {} }) }, { step: 1 })
  return `answered ${answer.action}`          // ctx.decodeState() is { step: 1 }
})
```

`sampleRequest(messages)` and `rootsRequest()` build the other two kinds.
`server.skill(path, skillMd, files)` and `server.skillsDir(dir)` serve skills
as `skill://` resources.

## `listen(options)`

`transport` is `'http'` (default) or `'stdio'`. HTTP options: `host`
(`127.0.0.1`), `port` (8000; 0 picks a free port), `path` (`/mcp`), `workers`,
`sampling`, `sseResponses`, `allowedOrigins`, `allowedHosts`,
`disableOriginValidation`, `disableHostValidation`, `maxBodySize`,
`sessionTtlSecs`, `maxSessions`, `protocolVersions`, `responseHeaders`.

It resolves to `{ port, host, url, close(), closed }`. `closed` settles when
the transport stops; over stdio that is when stdin closes, and the process then
exits by itself. A listening server is not garbage-collected: it runs
until `close()` or the end of the process.

Handlers run on the Node main thread; everything else runs on the engine's own
threads (`workers`, default the number of cores up to 4, or
`TOWER_MCP_WORKERS`).

## Building

```sh
npm run build     # cargo build --release, then copies the addon next to index.js
npm test          # node --test: the examples and the API over HTTP and stdio
                  # every test has a time limit (TOWER_MCP_TEST_TIMEOUT_MS, default 120000);
                  # a run that hangs fails and takes the servers it started with it
```

The layout is the usual napi-rs one: this package holds the JavaScript, and
each platform's binary is its own package under `npm/`
(`@tower-mcp/server-linux-x64-gnu`, `-linux-arm64-gnu`, `-linux-x64-musl`,
`-darwin-x64`, `-darwin-arm64`, `-win32-x64-msvc`), listed as optional
dependencies so npm installs only the one that matches. `native.js` loads it.
