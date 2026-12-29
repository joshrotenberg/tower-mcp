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

`McpServer` takes the same registrations, so a server ports by changing its
imports and replacing the transport and HTTP framework code with `listen()`:

```diff
-import { McpServer, ResourceTemplate } from '@modelcontextprotocol/sdk/server/mcp.js'
-import { StdioServerTransport } from '@modelcontextprotocol/sdk/server/stdio.js'
+import { McpServer, ResourceTemplate, StdioServerTransport } from '@tower-mcp/server'
 import { z } from 'zod'

 const server = new McpServer({ name: 'demo', version: '1.0.0' })

 server.registerTool('add', {
   description: 'Add two numbers',
   inputSchema: { a: z.number(), b: z.number() }
 }, async ({ a, b }) => ({ content: [{ type: 'text', text: String(a + b) }] }))

 await server.connect(new StdioServerTransport())       // unchanged
```

For streamable HTTP, delete the Express app, the `StreamableHTTPServerTransport`
and the session map, and write:

```js
await server.listen({ port: 3000, path: '/mcp' })
```

What carries over unchanged:

| Official SDK | Here |
|---|---|
| `registerTool(name, config, cb)`, `tool(name, [description], [shape], [annotations], cb)` | same; zod raw shapes and object schemas (zod 3 and 4) become JSON Schema the way the SDK makes it, and arguments are parsed with zod before the callback |
| `registerResource` / `resource`, fixed URIs and `ResourceTemplate` | same; `complete` callbacks answer `completion/complete`. A template's `list` callback is not used |
| `registerPrompt` / `prompt`, `completable()` | same |
| callback `extra`: `signal`, `requestId`, `_meta`, `sendNotification`, `sendRequest` | the context object answers to these names |
| a throw from a tool becomes `isError: true` with the error's message | same for `McpServer` |
| `McpError`, `ErrorCode` | exported |
| handles returned by registrations (`enable`, `disable`, `update`, `remove`) | before `listen()`; after it with `new McpServer(info, { dynamic: true })` |
| `server.sendToolListChanged()`, `sendLoggingMessage()`, `sendResourceUpdated()` | over HTTP, to every session |
| `connect(new StdioServerTransport())` | starts the engine's stdio transport |

What does not: `connect()` with any other transport (use `listen()`), the
low-level `server.server.setRequestHandler(...)`, `server.server.elicitInput()`
/ `createMessage()` outside a handler (inside one, use `extra.sendRequest` or
`ctx.elicit` / `ctx.sample`), experimental tasks, and OAuth helper routers.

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
and the message as text. In resource, prompt and completion handlers an error
with an integer `code` (for example `McpError`) becomes a JSON-RPC error with
that code, message and `data`; any other throw is an internal error. In tool
handlers the engine reports every failure as an `isError` result, so a coded
error's code appears in the text.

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

Requests to the client need a transport that can carry them: over HTTP pass
`listen({ sampling: true })`. Over stdio it is automatic when a handler's own
source calls `elicit`, `sample`, `listRoots`, `request` or `sendRequest`; if
the call sits in a helper function, pass `stdioClientRequests: true` to the
constructor.

## `listen(options)`

`transport` is `'http'` (default) or `'stdio'`. HTTP options: `host`
(`127.0.0.1`), `port` (8000; 0 picks a free port), `path` (`/mcp`), `workers`,
`sampling`, `sseResponses`, `allowedOrigins`, `allowedHosts`,
`disableOriginValidation`, `disableHostValidation`, `maxBodySize`,
`sessionTtlSecs`, `maxSessions`, `protocolVersions`, `responseHeaders`.

It resolves to `{ port, host, url, close(), closed }`. `closed` settles when
the transport stops; over stdio that is when stdin closes, and the process then
exits by itself.

Handlers run on the Node main thread; everything else runs on the engine's own
threads (`workers`, default the number of cores up to 4, or
`TOWER_MCP_WORKERS`).

## Building

```sh
npm run build     # cargo build --release, then copies the addon next to index.js
npm test          # node --test: the examples and the API over HTTP and stdio
```

The layout is the usual napi-rs one: this package holds the JavaScript, and
each platform's binary is its own package under `npm/`
(`@tower-mcp/server-linux-x64-gnu`, `-linux-arm64-gnu`, `-linux-x64-musl`,
`-darwin-x64`, `-darwin-arm64`, `-win32-x64-msvc`), listed as optional
dependencies so npm installs only the one that matches. `native.js` loads it.
