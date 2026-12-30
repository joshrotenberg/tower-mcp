// The JavaScript API: the official SDK's shapes (with zod), the context,
// return-value and error mapping, dynamic registration, start and stop.
import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { createRequire } from 'node:module'
import { after, before, describe, it } from 'node:test'
import { join } from 'node:path'
import { z } from 'zod'
import * as z3 from 'zod/v3'
import {
  Server, McpServer, McpError, ErrorCode, ToolError, ResourceTemplate, StdioServerTransport, InputRequired
} from '@tower-mcp/server'
import { HttpClient, StdioClient, messages, root } from './helpers.mjs'

const text = reply => reply.result.content[0].text
const DRAFT7 = 'http://json-schema.org/draft-07/schema#'

describe('a server written for the official SDK (test/fixtures/sdk-style.mjs), over stdio', () => {
  let client
  const asked = []
  before(async () => {
    client = new StdioClient(join(root, 'test/fixtures/sdk-style.mjs'))
    // Answer the server's own requests, as a client with these capabilities would.
    client.lines.on('line', line => {
      const message = JSON.parse(line)
      if (message.method === undefined || message.id === undefined) return
      asked.push(message)
      if (message.method === 'elicitation/create') {
        client.send({ jsonrpc: '2.0', id: message.id, result: { action: 'accept', content: { reply: 'yes' } } })
      } else if (message.method === 'roots/list') {
        client.send({ jsonrpc: '2.0', id: message.id, result: { roots: [{ uri: 'file:///work' }] } })
      }
    })
    const init = await client.request('initialize', {
      protocolVersion: '2025-06-18',
      capabilities: { elicitation: {}, roots: {} },
      clientInfo: { name: 'raw-test-client', version: '1.0.0' }
    })
    client.notify('notifications/initialized')
    client.init = init
  })
  after(() => client.end())

  it('advertises what the SDK would', () => {
    const { result } = client.init
    assert.deepEqual(result.serverInfo, { name: 'sdk-style', version: '1.2.3' })
    assert.equal(result.instructions, 'Ported from the official SDK.')
    assert.deepEqual(Object.keys(result.capabilities).sort(), ['completions', 'prompts', 'resources', 'tools'])
  })

  it('lists tools with JSON Schema made from the zod shapes', async () => {
    const { tools } = (await client.request('tools/list')).result
    const add = tools.find(t => t.name === 'add')
    assert.equal(add.title, 'Addition Tool')
    assert.equal(add.description, 'Add two numbers')
    assert.deepEqual(add.annotations, { readOnlyHint: true })
    assert.deepEqual(add.inputSchema, {
      $schema: DRAFT7,
      type: 'object',
      properties: { a: { type: 'number' }, b: { type: 'number', default: 10, description: 'defaults to ten' } },
      required: ['a']
    })
    assert.deepEqual(add.outputSchema, {
      $schema: DRAFT7,
      type: 'object',
      properties: { result: { type: 'number' } },
      required: ['result'],
      additionalProperties: false
    })
    assert.equal(tools.find(t => t.name === 'greet').description, 'Greet someone')
    assert.deepEqual(tools.find(t => t.name === 'ping').inputSchema, { type: 'object', properties: {} })
  })

  it('parses arguments with zod before the handler: defaults and coercion', async () => {
    const add = await client.request('tools/call', { name: 'add', arguments: { a: 1 } })
    assert.deepEqual(add.result.structuredContent, { result: 11 })
    assert.equal(text(await client.request('tools/call', { name: 'greet', arguments: { name: 'bo', shout: 'yes' } })), 'HELLO BO')
    assert.equal(text(await client.request('tools/call', { name: 'greet', arguments: { name: 'bo' } })), 'Hello bo')
  })

  it('reports a zod failure the way the SDK does', async () => {
    const reply = await client.request('tools/call', { name: 'greet', arguments: { name: 'b' } })
    assert.equal(reply.result.isError, true)
    assert.match(text(reply), /^MCP error -32602: Input validation error: Invalid arguments for tool greet: .+ at name$/)
  })

  it('calls a tool without a schema with only `extra`', async () => {
    assert.equal(text(await client.request('tools/call', { name: 'ping', arguments: {} })), 'pong')
    const reply = await client.request('tools/call', { name: 'no_args', arguments: {} })
    assert.equal(text(reply), `request ${reply.id} aborted=false`)
  })

  it('turns a thrown McpError into an isError result, as the SDK does', async () => {
    const reply = await client.request('tools/call', { name: 'explode', arguments: {} })
    assert.deepEqual(reply.result, { content: [{ type: 'text', text: 'MCP error -32602: bad thing' }], isError: true })
  })

  it('sends notifications through extra.sendNotification', async () => {
    client.notifications.length = 0
    const reply = await client.request('tools/call', { name: 'notify', arguments: { steps: 2 }, _meta: { progressToken: 'p' } })
    assert.equal(text(reply), 'ok')
    // Notifications travel on their own channel and may land just after the reply.
    for (let i = 0; i < 100 && client.notifications.length < 3; i++) await new Promise(resolve => setTimeout(resolve, 10))
    assert.deepEqual(client.notifications, [
      { jsonrpc: '2.0', method: 'notifications/progress', params: { progressToken: 'p', progress: 1, total: 2 } },
      { jsonrpc: '2.0', method: 'notifications/progress', params: { progressToken: 'p', progress: 2, total: 2 } },
      { jsonrpc: '2.0', method: 'notifications/message', params: { level: 'info', logger: 'notify', data: 'done' } }
    ])
  })

  it('asks the client: elicitation and roots', async () => {
    asked.length = 0
    const reply = await client.request('tools/call', { name: 'ask', arguments: { question: 'ok?' } })
    assert.equal(text(reply), 'accept:yes:1')
    assert.deepEqual(asked.map(m => m.method), ['elicitation/create', 'roots/list'])
    assert.equal(asked[0].params.message, 'ok?')
  })

  it('serves resources: a result object, bytes, a template, a coded error', async () => {
    const { resources } = (await client.request('resources/list')).result
    assert.deepEqual(resources, [
      { uri: 'docs://readme', name: 'readme', title: 'Read me', mimeType: 'text/markdown' },
      { uri: 'img://logo', name: 'logo' }
    ])
    const readme = await client.request('resources/read', { uri: 'docs://readme' })
    assert.deepEqual(readme.result.contents, [{ uri: 'docs://readme', text: '# hello' }])
    const logo = await client.request('resources/read', { uri: 'img://logo' })
    assert.deepEqual(logo.result.contents, [{ uri: 'img://logo', mimeType: 'application/octet-stream', blob: 'AQID' }])
    const templates = (await client.request('resources/templates/list')).result.resourceTemplates
    assert.deepEqual(templates, [{ uriTemplate: 'users://{userId}/profile', name: 'user', title: 'User profile' }])
    const user = await client.request('resources/read', { uri: 'users://ada/profile' })
    assert.deepEqual(user.result.contents, [{ uri: 'users://ada/profile', text: 'user ada' }])
    const nobody = await client.request('resources/read', { uri: 'users://nobody/profile' })
    assert.deepEqual(nobody.error, { code: -32602, message: 'MCP error -32602: no user nobody', data: { userId: 'nobody' } })
  })

  it('serves prompts with arguments taken from the zod shape', async () => {
    const { prompts } = (await client.request('prompts/list')).result
    assert.deepEqual(prompts.find(p => p.name === 'review'), {
      name: 'review',
      title: 'Code review',
      description: 'Review code',
      arguments: [
        { name: 'code', description: 'the code', required: true },
        { name: 'language', required: false }
      ]
    })
    const reply = await client.request('prompts/get', { name: 'review', arguments: { code: 'x', language: 'rust' } })
    assert.deepEqual(reply.result.messages, [{ role: 'user', content: { type: 'text', text: 'Review this rust:\nx' } }])
    const hello = await client.request('prompts/get', { name: 'hello' })
    assert.equal(hello.result.messages[0].role, 'assistant')
    const missing = await client.request('prompts/get', { name: 'review', arguments: {} })
    assert.equal(missing.error.code, -32602)
  })

  it('completes from completable() and ResourceTemplate callbacks', async () => {
    const prompt = await client.request('completion/complete', {
      ref: { type: 'ref/prompt', name: 'review' }, argument: { name: 'language', value: 'ru' }
    })
    assert.deepEqual(prompt.result.completion.values, ['rust', 'ruby'])
    const resource = await client.request('completion/complete', {
      ref: { type: 'ref/resource', uri: 'users://{userId}/profile' }, argument: { name: 'userId', value: 'a' }
    })
    assert.deepEqual(resource.result.completion.values, ['ada', 'alan'])
  })
})

describe('Server in process', () => {
  let server, handle, client
  const events = []
  before(async () => {
    server = new Server({ name: 'api', version: '9.9.9', requestStateKey: 'k'.repeat(32) })
    const empty = { type: 'object', properties: {} }
    server.tool('string', { description: 's' }, () => 'plain')
    server.tool('object', { description: 'o' }, () => ({ a: 1, b: [true] }))
    server.tool('nothing', { description: 'n' }, () => undefined)
    server.tool('number', { description: 'n' }, () => 42)
    server.tool('block', { description: 'b' }, () => ({ type: 'image', data: 'AAAA', mimeType: 'image/png' }))
    server.tool('blocks', { description: 'b' }, async () => ['one', { type: 'text', text: 'two' }])
    server.tool('full', { description: 'f' }, () => ({ content: [{ type: 'text', text: 'x' }], isError: true }))
    server.tool('throws_string', { description: 't' }, () => { throw 'a string' }) // eslint-disable-line no-throw-literal
    server.tool('rejects', { description: 't' }, async () => { throw new ToolError('async no') })
    server.tool('state', { description: 'round-trips signed request state', inputSchema: empty }, (args, ctx) => {
      const token = ctx.encodeState({ step: 2 })
      return { token: typeof token, decoded: ctx.decodeState(token), meta: ctx.requestMeta, progressToken: ctx.progressToken }
    })
    server.tool('wait', { description: 'waits until cancelled', inputSchema: empty }, (args, ctx) => new Promise((resolve, reject) => {
      events.push('started')
      ctx.signal.addEventListener('abort', () => {
        events.push(`aborted cancelled=${ctx.isCancelled()}`)
        reject(new Error('aborted'))
      })
    }))
    server.tool('v3', {
      description: 'a zod 3 shape',
      inputSchema: { q: z3.z.string().min(1).describe('query'), limit: z3.z.number().int().max(50).default(5), tags: z3.z.array(z3.z.enum(['a', 'b'])).optional() }
    }, ({ q, limit, tags }) => `${q}:${limit}:${tags}`)
    server.tool('v4object', { description: 'a zod 4 object', inputSchema: z.object({ n: z.coerce.number(), s: z.string().trim() }) },
      ({ n, s }) => `${typeof n}:${n}:${s}`)
    server.resource('mem://json', { name: 'json' }, () => ({ k: 'v' }))
    server.resource('mem://text', { name: 'text', mimeType: 'text/plain' }, async (uri) => `at ${uri.href}`)
    server.resource('mem://gone', { name: 'gone' }, () => { throw new McpError(-32002, 'Resource not found', { uri: 'mem://gone' }) })
    server.resource('mem://broken', { name: 'broken' }, () => { throw new Error('boom') })
    server.registerResource('item', new ResourceTemplate('mem://items/{id}'), { mimeType: 'text/plain' }, (uri, { id }) => `item ${id}`)
    server.prompt('plain', { description: 'p', arguments: [{ name: 'x', required: true }] }, ({ x }) => `x=${x}`)
    server.prompt('many', { description: 'm' }, () => ['first', { role: 'assistant', content: 'second' }])
    server.prompt('coded', { description: 'c' }, () => { throw new McpError(ErrorCode.InvalidParams, 'no such thing') })
    handle = await server.listen({ port: 0 })
    client = new HttpClient(handle.url)
    await client.initialize()
  })
  after(() => handle.close())

  const call = (name, args = {}, meta) => client.request('tools/call', { name, arguments: args, ...(meta ? { _meta: meta } : {}) })

  it('binds a free port and reports it', () => {
    assert.ok(handle.port > 0)
    assert.equal(handle.url, `http://127.0.0.1:${handle.port}/mcp`)
    assert.equal(server.isConnected(), true)
  })

  it('maps return values to tool results', async () => {
    assert.deepEqual((await call('string')).result, { content: [{ type: 'text', text: 'plain' }] })
    assert.deepEqual((await call('object')).result, {
      content: [{ type: 'text', text: '{"a":1,"b":[true]}' }], structuredContent: { a: 1, b: [true] }
    })
    assert.deepEqual((await call('nothing')).result, { content: [] })
    assert.deepEqual((await call('number')).result, { content: [{ type: 'text', text: '42' }] })
    assert.deepEqual((await call('block')).result, { content: [{ type: 'image', data: 'AAAA', mimeType: 'image/png' }] })
    assert.deepEqual((await call('blocks')).result, { content: [{ type: 'text', text: 'one' }, { type: 'text', text: 'two' }] })
    assert.deepEqual((await call('full')).result, { content: [{ type: 'text', text: 'x' }], isError: true })
  })

  it('maps throws and rejections to isError results', async () => {
    assert.deepEqual((await call('throws_string')).result, { content: [{ type: 'text', text: 'a string' }], isError: true })
    assert.deepEqual((await call('rejects')).result, { content: [{ type: 'text', text: 'async no' }], isError: true })
  })

  it('exposes request state, meta and the progress token', async () => {
    const seen = (await call('state', {}, { progressToken: 'pt', custom: 1 })).result.structuredContent
    assert.equal(seen.token, 'string')
    assert.deepEqual(seen.decoded, { step: 2 })
    assert.equal(seen.progressToken, 'pt')
    assert.equal(seen.meta.custom, 1)
  })

  it('aborts ctx.signal when the client cancels', async () => {
    events.length = 0
    const own = new HttpClient(handle.url)
    await own.initialize()
    const pending = own.post({ jsonrpc: '2.0', id: 'w1', method: 'tools/call', params: { name: 'wait', arguments: {} } })
      .then(response => response.text())
    while (!events.includes('started')) await new Promise(resolve => setTimeout(resolve, 5))
    await own.notify('notifications/cancelled', { requestId: 'w1' })
    await pending
    for (let i = 0; i < 100 && events.length < 2; i++) await new Promise(resolve => setTimeout(resolve, 10))
    assert.equal(events.length, 2, JSON.stringify(events))
    assert.match(events[1], /^aborted/)
  })

  it('aborts ctx.signal when the client drops the connection', async () => {
    events.length = 0
    const own = new HttpClient(handle.url)
    await own.initialize()
    const abort = new AbortController()
    const pending = own.post({ jsonrpc: '2.0', id: 'w2', method: 'tools/call', params: { name: 'wait', arguments: {} } }, { signal: abort.signal })
      .catch(() => 'dropped')
    while (!events.includes('started')) await new Promise(resolve => setTimeout(resolve, 5))
    abort.abort()
    assert.equal(await pending, 'dropped')
    for (let i = 0; i < 100 && events.length < 2; i++) await new Promise(resolve => setTimeout(resolve, 10))
    assert.equal(events.length, 2, JSON.stringify(events))
  })

  it('converts a zod 3 shape without zod-to-json-schema and parses with it', async () => {
    const { tools } = (await client.request('tools/list')).result
    assert.deepEqual(tools.find(t => t.name === 'v3').inputSchema, {
      type: 'object',
      properties: {
        q: { type: 'string', minLength: 1, description: 'query' },
        limit: { type: 'integer', maximum: 50, default: 5 },
        tags: { type: 'array', items: { type: 'string', enum: ['a', 'b'] } }
      },
      required: ['q'],
      additionalProperties: false,
      $schema: DRAFT7
    })
    assert.equal(text(await call('v3', { q: 'x' })), 'x:5:undefined')
    const invalid = await call('v3', { q: '', limit: 99 })
    assert.equal(invalid.error.code, -32602)
    assert.match(invalid.error.message, /Invalid arguments for tool v3/)
  })

  it('accepts a zod 4 object schema and hands the handler coerced values', async () => {
    assert.equal(text(await call('v4object', { n: '42', s: '  x ' })), 'number:42:x')
  })

  it('maps resource return values and errors', async () => {
    const read = async uri => client.request('resources/read', { uri })
    assert.deepEqual((await read('mem://json')).result.contents, [{ uri: 'mem://json', mimeType: 'application/json', text: '{"k":"v"}' }])
    assert.deepEqual((await read('mem://text')).result.contents, [{ uri: 'mem://text', mimeType: 'text/plain', text: 'at mem://text' }])
    assert.deepEqual((await read('mem://items/7')).result.contents, [{ uri: 'mem://items/7', mimeType: 'text/plain', text: 'item 7' }])
    assert.deepEqual((await read('mem://gone')).error, { code: -32002, message: 'MCP error -32002: Resource not found', data: { uri: 'mem://gone' } })
    const broken = (await read('mem://broken')).error
    assert.equal(broken.code, -32603)
    assert.match(broken.message, /boom/)
  })

  it('maps prompt return values and errors', async () => {
    const get = (name, args) => client.request('prompts/get', { name, arguments: args })
    assert.deepEqual((await get('plain', { x: '1' })).result.messages, [{ role: 'user', content: { type: 'text', text: 'x=1' } }])
    assert.deepEqual((await get('many')).result.messages, [
      { role: 'user', content: { type: 'text', text: 'first' } },
      { role: 'assistant', content: { type: 'text', text: 'second' } }
    ])
    assert.equal((await get('coded')).error.code, -32602)
  })

  it('refuses a second listen() and changes to a static server', async () => {
    await assert.rejects(server.listen({ port: 0 }), /already listening/)
    assert.throws(() => server.tool('late', { description: 'l' }, () => 'x'), /dynamic: true/)
  })

  it('explains connect() with an HTTP transport', async () => {
    class StreamableHTTPServerTransport {}
    await assert.rejects(new Server({ name: 'x' }).connect(new StreamableHTTPServerTransport()), /server\.listen/)
    assert.equal(typeof StdioServerTransport, 'function')
  })
})

describe('a dynamic server', () => {
  it('adds, updates, disables and removes tools while serving, and notifies', async () => {
    const server = new McpServer({ name: 'dyn', version: '1' }, { dynamic: true, capabilities: { logging: {} } })
    const a = server.registerTool('a', { description: 'A' }, () => ({ content: [{ type: 'text', text: 'a' }] }))
    const handle = await server.listen({ port: 0 })
    const client = new HttpClient(handle.url)
    await client.initialize()
    const stream = await client.listen()
    const names = async () => (await client.request('tools/list')).result.tools.map(t => `${t.name}:${t.description}`)
    try {
      assert.deepEqual(await names(), ['a:A'])
      const b = server.tool('b', 'B', async () => ({ content: [{ type: 'text', text: 'b' }] }))
      assert.deepEqual(await names(), ['a:A', 'b:B'])
      assert.equal(text(await client.request('tools/call', { name: 'b', arguments: {} })), 'b')
      a.disable()
      assert.deepEqual(await names(), ['b:B'])
      a.enable()
      b.remove()
      a.update({ description: 'A2', callback: () => ({ content: [{ type: 'text', text: 'a2' }] }) })
      assert.deepEqual(await names(), ['a:A2'])
      assert.equal(text(await client.request('tools/call', { name: 'a', arguments: {} })), 'a2')
      await stream.until(m => m.method === 'notifications/tools/list_changed')
      assert.equal(await server.sendLoggingMessage({ level: 'warning', data: { n: 1 }, logger: 'app' }), true)
      const log = await stream.until(m => m.method === 'notifications/message')
      assert.deepEqual(log.params, { level: 'warning', logger: 'app', data: { n: 1 } })
    } finally {
      await stream.close()
      await handle.close()
    }
  })
})

describe('multi-round-trip tools (2026-07-28)', () => {
  it('lets an mrtr tool return InputRequired', async () => {
    const server = new Server({ name: 'mrtr' })
    server.tool('confirm', { description: 'asks first', mrtr: true, inputSchema: { type: 'object', properties: {} } }, (args, ctx) => {
      const answers = ctx.inputResponses
      if (!answers) {
        return new InputRequired({
          inputRequests: { ok: { method: 'elicitation/create', params: { message: 'Sure?', requestedSchema: { type: 'object', properties: {} } } } }
        })
      }
      return `answered ${Object.keys(answers).join(',')}`
    })
    const handle = await server.listen({ port: 0 })
    try {
      const post = async params => {
        const response = await fetch(handle.url, {
          method: 'POST',
          headers: { 'content-type': 'application/json', accept: 'application/json, text/event-stream', 'mcp-protocol-version': '2026-07-28', 'mcp-method': 'tools/call', 'mcp-name': 'confirm' },
          body: JSON.stringify({
            jsonrpc: '2.0',
            id: 1,
            method: 'tools/call',
            params: {
              ...params,
              _meta: {
                'io.modelcontextprotocol/protocolVersion': '2026-07-28',
                'io.modelcontextprotocol/clientInfo': { name: 'raw', version: '1' },
                'io.modelcontextprotocol/clientCapabilities': { elicitation: {} }
              }
            }
          })
        })
        return JSON.parse(await response.text())
      }
      const first = await post({ name: 'confirm', arguments: {} })
      assert.equal(first.result.resultType, 'input_required', JSON.stringify(first))
      assert.ok(first.result.inputRequests.ok)
      const second = await post({ name: 'confirm', arguments: {}, inputResponses: { ok: { action: 'accept', content: {} } } })
      assert.equal(second.result.content[0].text, 'answered ok', JSON.stringify(second))
    } finally {
      await handle.close()
    }
  })
})

describe('what the binding adds to the engine\'s defaults', () => {
  const up = async (server, options = {}) => {
    const handle = await server.listen({ port: 0, ...options })
    return { handle, client: new HttpClient(handle.url) }
  }

  it('gives a handler the caller\'s identity when the transport authenticates (ctx.auth, ctx.authInfo)', async () => {
    const server = new Server({ name: 'auth' })
    server.tool('who', { description: 'w' }, (args, ctx) => ({ auth: ctx.auth, info: ctx.authInfo }))
    const { handle } = await up(server, { auth: { type: 'bearer', tokens: [{ token: 'tok-1', subject: 'ada', scopes: ['read'] }] } })
    try {
      const post = async (token, body) => fetch(handle.url, {
        method: 'POST',
        headers: {
          'content-type': 'application/json',
          accept: 'application/json, text/event-stream',
          ...(token ? { authorization: `Bearer ${token}` } : {})
        },
        body: JSON.stringify(body)
      })
      const init = { jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'c', version: '1' } } }
      assert.equal((await post(undefined, init)).status, 401)
      assert.equal((await post('wrong', init)).status, 401)
      const opened = await post('tok-1', init)
      assert.equal(opened.status, 200)
      await opened.text()
      const session = opened.headers.get('mcp-session-id')
      const response = await fetch(handle.url, {
        method: 'POST',
        headers: { 'content-type': 'application/json', accept: 'application/json, text/event-stream', authorization: 'Bearer tok-1', 'mcp-session-id': session },
        body: JSON.stringify({ jsonrpc: '2.0', id: 2, method: 'tools/call', params: { name: 'who', arguments: {} } })
      })
      const [reply] = messages(response.headers.get('content-type'), await response.text())
      const seen = reply.result.structuredContent
      assert.equal(seen.auth.subject, 'ada')
      assert.deepEqual(seen.auth.scopes, ['read'])
      assert.equal(seen.info.clientId, 'ada')
      assert.deepEqual(seen.info.scopes, ['read'])
    } finally {
      await handle.close()
    }
  })

  it('has no identity without auth, and knows the client\'s capabilities and the session', async () => {
    const server = new Server({ name: 'ctx' })
    server.tool('ctx', { description: 'c' }, (args, ctx) => ({
      auth: ctx.auth, info: ctx.authInfo === undefined, capabilities: ctx.clientCapabilities, session: ctx.sessionId
    }))
    const { handle, client } = await up(server)
    try {
      await client.request('initialize', { protocolVersion: '2025-06-18', capabilities: { roots: { listChanged: true } }, clientInfo: { name: 'c', version: '1' } })
      await client.notify('notifications/initialized')
      const seen = (await client.request('tools/call', { name: 'ctx', arguments: {} })).result.structuredContent
      assert.equal(seen.auth, null)
      assert.equal(seen.info, true)
      assert.deepEqual(seen.capabilities, { roots: { listChanged: true } })
      assert.equal(seen.session, client.session)
    } finally {
      await handle.close()
    }
  })

  it('lists in name order by default and in registration order with registrationOrder', async () => {
    for (const [registrationOrder, expected] of [[undefined, ['alpha', 'mid', 'zeta']], [true, ['zeta', 'alpha', 'mid']]]) {
      const server = new Server({ name: 'order', registrationOrder })
      for (const name of ['zeta', 'alpha', 'mid']) {
        server.tool(name, { description: name }, () => name)
        server.prompt(name, { description: name }, () => name)
        server.resource(name, `x://${name}`, { description: name }, () => name)
      }
      const { handle, client } = await up(server)
      try {
        await client.initialize()
        assert.deepEqual((await client.request('tools/list')).result.tools.map(t => t.name), expected)
        assert.deepEqual((await client.request('prompts/list')).result.prompts.map(t => t.name), expected)
        assert.deepEqual((await client.request('resources/list')).result.resources.map(t => t.name), expected)
      } finally {
        await handle.close()
      }
    }
  })

  it('McpServer with dynamic: true advertises only the kinds that have something registered', async () => {
    const server = new McpServer({ name: 'dyn', version: '1', dynamic: true })
    server.tool('zeta', () => ({ content: [] }))
    server.tool('alpha', () => ({ content: [] }))
    const { handle, client } = await up(server)
    try {
      const init = await client.initialize()
      assert.deepEqual(Object.keys(init.result.capabilities), ['tools'])
      assert.deepEqual((await client.request('tools/list')).result.tools.map(t => t.name), ['zeta', 'alpha'])
      const unknown = await client.request('tools/call', { name: 'nope', arguments: {} })
      assert.deepEqual(unknown.result, { content: [{ type: 'text', text: 'MCP error -32602: Tool nope not found' }], isError: true })
      // A kind that was not there at listen() cannot be added later: say so instead of losing it.
      assert.throws(() => server.prompt('late', () => ({ messages: [] })), /started without prompts/)
    } finally {
      await handle.close()
    }
  })

  it('answers with the JSON-RPC error a tool threw with a code, and isError otherwise', async () => {
    const server = new Server({ name: 'errors' })
    server.tool('coded', { description: 'c' }, () => { throw new McpError(-32001, 'denied', { why: 'x' }) })
    server.tool('plain', { description: 'p' }, () => { throw new Error('plain') })
    const { handle, client } = await up(server)
    try {
      await client.initialize()
      assert.deepEqual((await client.request('tools/call', { name: 'coded', arguments: {} })).error,
        { code: -32001, message: 'MCP error -32001: denied', data: { why: 'x' } })
      assert.deepEqual((await client.request('tools/call', { name: 'plain', arguments: {} })).result,
        { content: [{ type: 'text', text: 'plain' }], isError: true })
    } finally {
      await handle.close()
    }
  })

  it('serves skills registered with skill()', async () => {
    const server = new Server({ name: 'skills' })
    server.skill('greeting', '---\nname: greeting\ndescription: Say hello.\n---\n# Greeting\n', { 'notes.txt': 'note' })
    const { handle, client } = await up(server)
    try {
      await client.initialize()
      const { resources } = (await client.request('resources/list')).result
      const skill = resources.find(r => r.uri.endsWith('greeting/SKILL.md'))
      assert.ok(skill, JSON.stringify(resources))
      const read = await client.request('resources/read', { uri: skill.uri })
      assert.match(read.result.contents[0].text, /# Greeting/)
    } finally {
      await handle.close()
    }
  })
})

describe('stdio without the source scan', () => {
  // The whole input arrives at once, as from `printf ... | server`: every
  // request after `initialize` must still be answered as initialized.
  it('answers requests that were piped in behind initialize, and asks the client from any handler', () => {
    const script = `
      const { Server } = require(${JSON.stringify(root)})
      const server = new Server({ name: 'piped' })
      // Nothing in this source names the request it sends.
      const how = ['roots', 'request'].reverse()
      server.tool('ask', { description: 'a' }, async (args, ctx) => JSON.stringify(await ctx[how[0]](how[1] + '/list')))
      server.listen({ transport: 'stdio' })`
    const input = [
      { jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: '2025-06-18', capabilities: { roots: {} }, clientInfo: { name: 'c', version: '1' } } },
      { jsonrpc: '2.0', method: 'notifications/initialized' },
      { jsonrpc: '2.0', id: 2, method: 'tools/list' },
      { jsonrpc: '2.0', id: 3, method: 'tools/call', params: { name: 'ask', arguments: {} } }
    ].map(m => JSON.stringify(m)).join('\n') + '\n'
    // The answer to the server's own request is in the input too; its id is the engine's first.
    const run = spawnSync(process.execPath, ['-e', script], { input, encoding: 'utf8', timeout: 10_000 })
    const out = run.stdout.trim().split('\n').map(line => JSON.parse(line))
    assert.equal(out[0].id, 1, run.stdout + run.stderr)
    assert.ok(out[0].result.serverInfo)
    assert.deepEqual(out.find(m => m.id === 2).result.tools.map(t => t.name), ['ask'])
    const asked = out.find(m => m.method === 'roots/list')
    assert.ok(asked, 'the server did not send roots/list over stdio: ' + run.stdout)
  })
})

describe('start and stop', () => {
  it('loads through require() too', () => {
    const cjs = createRequire(import.meta.url)('@tower-mcp/server')
    assert.equal(cjs.Server, Server)
    assert.match(cjs.engineVersion, /^\d+\.\d+\.\d+/)
  })

  it('frees the port and lets the process exit after close()', () => {
    const script = `
      const { Server } = require(${JSON.stringify(root)})
      ;(async () => {
        const server = new Server({ name: 'x' })
        server.tool('t', { description: 't' }, () => 'ok')
        const first = await server.listen({ port: 0 })
        await first.close()
        const second = await server.listen({ port: first.port })
        const response = await fetch(second.url, { method: 'POST', headers: { 'content-type': 'application/json', accept: 'application/json, text/event-stream' }, body: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'c', version: '1' } } }) })
        console.log(response.status, second.port === first.port)
        await response.text()
        await server.close()
        await second.closed
      })()`
    const run = spawnSync(process.execPath, ['-e', script], { encoding: 'utf8', timeout: 10_000 })
    assert.equal(run.status, 0, run.stderr)
    assert.equal(run.stdout.trim(), '200 true')
  })

  it('reports a port that is taken', async () => {
    const first = new Server({ name: 'one' })
    const handle = await first.listen({ port: 0 })
    try {
      await assert.rejects(new Server({ name: 'two' }).listen({ port: handle.port }), /cannot listen|in use/i)
    } finally {
      await handle.close()
    }
  })

  it('rejects a bad schema at listen(), naming the tool', async () => {
    const server = new Server({ name: 'bad' })
    server.tool('broken', { description: 'b', inputSchema: { type: 'no-such-type' } }, () => 'x')
    await assert.rejects(server.listen({ port: 0 }), /broken/)
  })
})
