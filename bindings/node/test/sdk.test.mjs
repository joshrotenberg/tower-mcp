// The official SDK's API from `@tower-mcp/server/sdk/*` (1.x) and
// `@tower-mcp/server/v2` (2.x): servers written for the SDK with only their
// imports changed. What is asserted was first observed on the SDKs
// themselves, by recording the same files against SDK 1.32.3 / 2.6.0 and
// replaying them here (bindings/ports/replay).
import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { existsSync } from 'node:fs'
import { after, before, describe, it } from 'node:test'
import { join } from 'node:path'
import * as v1 from '@tower-mcp/server/sdk/types.js'
import { McpServer, ResourceTemplate } from '@tower-mcp/server/sdk/server/mcp.js'
import { Server } from '@tower-mcp/server/sdk/server/index.js'
import { StreamableHTTPServerTransport } from '@tower-mcp/server/sdk/server/streamableHttp.js'
import { UriTemplate } from '@tower-mcp/server/sdk/shared/uriTemplate.js'
import * as v2 from '@tower-mcp/server/v2'
import { HttpClient, StdioClient, root } from './helpers.mjs'

const fixture = name => join(root, 'test/fixtures', name)
const text = reply => reply.result.content[0].text
const CLIENT = {
  protocolVersion: '2025-06-18',
  capabilities: { elicitation: {}, roots: {} },
  clientInfo: { name: 'raw-test-client', version: '1.0.0' }
}

describe('the low-level Server with setRequestHandler (test/fixtures/sdk-low.mjs)', () => {
  let client
  let init
  const rootsRequests = []
  before(async () => {
    client = new StdioClient(fixture('sdk-low.mjs'))
    client.lines.on('line', line => {
      const message = JSON.parse(line)
      if (message.method === 'elicitation/create') {
        client.send({ jsonrpc: '2.0', id: message.id, result: { action: 'accept', content: { ok: true } } })
      } else if (message.method === 'roots/list') {
        rootsRequests.push(message)
        client.send({ jsonrpc: '2.0', id: message.id, result: { roots: [{ uri: 'file:///work' }] } })
      }
    })
    init = await client.request('initialize', CLIENT)
    client.notify('notifications/initialized')
  })
  after(() => client.end())

  it('advertises the declared capabilities and nothing of the hidden plumbing', async () => {
    assert.deepEqual(init.result.serverInfo, { name: 'low', version: '2.0.0' })
    assert.deepEqual(Object.keys(init.result.capabilities).sort(), ['logging', 'prompts', 'resources', 'tools'])
    const { tools } = (await client.request('tools/list')).result
    assert.deepEqual(tools.map(t => t.name), ['write', 'about', 'ask', 'later', 'wait'])
    assert.deepEqual(tools[0], {
      name: 'write',
      description: 'Write.',
      inputSchema: { type: 'object', properties: { path: { type: 'string' } }, required: ['path'] },
      annotations: { destructiveHint: true }
    })
    assert.deepEqual(tools[1]._meta, { ui: { resourceUri: 'ui://x' } })
  })

  it('returns what the handler returned, in the order it returned it', async () => {
    const call = await client.request('tools/call', { name: 'write', arguments: { path: '/x' } })
    assert.deepEqual(call.result, { content: [{ type: 'text', text: 'wrote /x' }], structuredContent: { path: '/x' }, _meta: { took: 1 } })
    assert.deepEqual((await client.request('resources/list')).result.resources,
      [{ uri: 'mem://b', name: 'b' }, { uri: 'mem://a', name: 'a', size: 3 }])
    assert.deepEqual((await client.request('resources/read', { uri: 'mem://a' })).result.contents,
      [{ uri: 'mem://a', mimeType: 'text/plain', text: 'aaa' }])
    assert.deepEqual((await client.request('prompts/list')).result.prompts,
      [{ name: 'p2', arguments: [{ name: 'x', required: true }] }, { name: 'p1' }])
    assert.deepEqual((await client.request('prompts/get', { name: 'p1' })).result.messages,
      [{ role: 'user', content: { type: 'text', text: 'one' } }])
  })

  it('answers with the JSON-RPC error the handler threw, as the SDK does', async () => {
    const coded = await client.request('tools/call', { name: 'write', arguments: {} })
    assert.deepEqual(coded.error, { code: -32602, message: 'MCP error -32602: path is required', data: { field: 'path' } })
    const plain = await client.request('tools/call', { name: 'nope', arguments: {} })
    assert.deepEqual(plain.error, { code: -32603, message: 'Unknown tool: nope' })
    const read = await client.request('resources/read', { uri: 'mem://zzz' })
    assert.deepEqual(read.error, { code: -32600, message: 'MCP error -32600: Unknown resource: mem://zzz' })
    assert.deepEqual((await client.request('prompts/get', { name: 'zzz' })).error, { code: -32603, message: 'no such prompt' })
    // No handler was set for this method.
    assert.equal((await client.request('resources/templates/list')).error.code, -32601)
  })

  it('knows the client, runs oninitialized and passes the request id and _meta', async () => {
    const reply = await client.request('tools/call', { name: 'about', arguments: {}, _meta: { progressToken: 'p1' } })
    const seen = JSON.parse(text(reply))
    assert.deepEqual(seen.client, CLIENT.clientInfo)
    assert.deepEqual(seen.capabilities, ['elicitation', 'roots'])
    assert.deepEqual(seen.events, ['initialized'])
    assert.equal(seen.requestId, reply.id)
    assert.deepEqual(seen.meta, { progressToken: 'p1' })
  })

  it('sends server requests over stdio from server.listRoots() and server.elicitInput()', async () => {
    const seen = JSON.parse(text(await client.request('tools/call', { name: 'ask', arguments: {} })))
    assert.deepEqual(seen, { roots: [{ uri: 'file:///work' }], answer: { action: 'accept', content: { ok: true } } })
    // listRoots() has no params: the request has no `params` member, as the SDK writes it.
    assert.deepEqual(rootsRequests.map(request => Object.keys(request).sort()), [['id', 'jsonrpc', 'method']])
  })

  it('sends notifications after the request that caused them has been answered', async () => {
    client.notifications.length = 0
    await client.request('tools/call', { name: 'later', arguments: {} })
    for (let i = 0; i < 100 && client.notifications.length < 2; i++) await new Promise(resolve => setTimeout(resolve, 10))
    assert.deepEqual(client.notifications.map(n => n.method), ['notifications/message', 'notifications/tools/list_changed'])
    assert.deepEqual(client.notifications[0].params, { level: 'info', data: 'afterwards' })
  })

  it('aborts extra.signal on a cancel and sends no answer, as the SDK does', async () => {
    client.notifications.length = 0
    const id = 'wait-1'
    let answered = false
    client.waiting.set(id, () => { answered = true })
    client.send({ jsonrpc: '2.0', id, method: 'tools/call', params: { name: 'wait', arguments: {} } })
    await new Promise(resolve => setTimeout(resolve, 50))
    client.notify('notifications/cancelled', { requestId: id })
    for (let i = 0; i < 100 && !client.notifications.length; i++) await new Promise(resolve => setTimeout(resolve, 10))
    assert.deepEqual(client.notifications.map(n => n.params.data), ['aborted'])
    await new Promise(resolve => setTimeout(resolve, 100))
    assert.equal(answered, false)
    client.waiting.delete(id)
  })
})

describe('a low-level Server with its own handshake (test/fixtures/sdk-handshake.mjs)', () => {
  it('answers initialize from the server\'s handler and runs oninitialized before the next request is served', async () => {
    const client = new StdioClient(fixture('sdk-handshake.mjs'))
    try {
      const init = await client.request('initialize', CLIENT)
      assert.equal(init.result.instructions, 'hello raw-test-client')
      assert.equal(init.result.protocolVersion, '2025-06-18')
      assert.deepEqual(init.result.serverInfo, { name: 'handshake', version: '1.0.0' })
      client.notify('notifications/initialized')
      // The notification alone runs the callback: no request has to follow.
      for (let i = 0; i < 200 && client.notifications.length < 1; i++) await new Promise(resolve => setTimeout(resolve, 10))
      assert.equal(client.notifications.length, 1)
      await client.request('ping')
      assert.deepEqual(client.notifications.map(n => n.params), [{ level: 'info', data: 'ready for raw-test-client' }])
      assert.deepEqual((await client.request('tools/list')).result, { tools: [] })
      assert.equal(client.notifications.length, 1)
    } finally {
      client.end()
    }
  })
})

describe('McpServer of SDK 1.x (test/fixtures/sdk-v1.mjs)', () => {
  let client
  let init
  const call = (name, args) => client.request('tools/call', { name, arguments: args })
  before(async () => {
    client = new StdioClient(fixture('sdk-v1.mjs'))
    init = await client.request('initialize', CLIENT)
    client.notify('notifications/initialized')
  })
  after(() => client.end())

  it('advertises the capabilities the SDK registers', () => {
    // The SDK sends `resources: { listChanged: true }`; the engine always writes `subscribe` too.
    assert.deepEqual(init.result.capabilities, {
      logging: {},
      completions: {},
      tools: { listChanged: true },
      resources: { subscribe: false, listChanged: true },
      prompts: { listChanged: true }
    })
    assert.equal(init.result.instructions, 'probe')
  })

  it('lists tools in registration order, in the SDK\'s shape', async () => {
    const { tools } = (await client.request('tools/list')).result
    assert.deepEqual(tools.map(t => t.name), ['zeta', 'alpha', 'mid', 'obj', 'badout', 'coded', 'iserr', 'log'])
    assert.deepEqual(tools[0], { name: 'zeta', inputSchema: { type: 'object', properties: {} }, execution: { taskSupport: 'forbidden' } })
    assert.deepEqual(tools[1], {
      name: 'alpha',
      description: 'Described.',
      inputSchema: {
        $schema: 'http://json-schema.org/draft-07/schema#',
        type: 'object',
        properties: {
          q: { type: 'string', minLength: 1, description: 'query' },
          n: { type: 'integer', minimum: -9007199254740991, maximum: 9007199254740991 }
        },
        required: ['q']
      },
      annotations: { readOnlyHint: true },
      execution: { taskSupport: 'forbidden' }
    })
    const obj = tools[3]
    assert.equal(obj.title, 'Object schema')
    assert.deepEqual(obj.annotations, { title: 'Annot', destructiveHint: false })
    assert.deepEqual(obj._meta, { 'x/y': 1 })
    assert.deepEqual(obj.outputSchema.required, ['ok', 'n'])
  })

  it('answers tool failures the way the SDK does: isError results', async () => {
    assert.equal(text(await call('alpha', { q: 'x', n: 3 })), 'x:3')
    assert.equal(text(await call('mid', { tags: ['a', 'b'] })), 'now:a,b:object:function')
    assert.deepEqual((await call('obj', { s: 'abc' })).result, { content: [], structuredContent: { ok: true, n: 3 } })

    const unknown = await call('nope', {})
    assert.deepEqual(unknown.result, { content: [{ type: 'text', text: 'MCP error -32602: Tool nope not found' }], isError: true })
    const invalid = await call('alpha', { q: '', n: 1.5 })
    assert.equal(invalid.result.isError, true)
    assert.match(text(invalid), /^MCP error -32602: Input validation error: Invalid arguments for tool alpha: /)
    assert.match(text(await call('badout', {})), /^MCP error -32602: Output validation error: Invalid structured content for tool badout: /)
    assert.deepEqual((await call('coded', { c: -32000 })).result,
      { content: [{ type: 'text', text: 'MCP error -32000: coded failure' }], isError: true })
    // The one error the SDK lets through.
    assert.equal((await call('coded', { c: -32042 })).error.code, -32042)
    assert.deepEqual((await call('iserr', {})).result, { content: [{ type: 'text', text: 'bad' }], isError: true })
  })

  it('sends logging notifications from the server and from extra.sendNotification', async () => {
    client.notifications.length = 0
    assert.equal(text(await call('log', {})), 'logged')
    // Over stdio the engine may write a notification just after the answer
    // (bindings/ENGINE_PROPOSALS.md), so wait for both instead of asserting the order.
    for (let i = 0; i < 100 && client.notifications.length < 2; i++) await new Promise(resolve => setTimeout(resolve, 10))
    assert.deepEqual(client.notifications.map(n => n.params), [{ level: 'info', data: 'hello' }, { level: 'warning', data: { a: 1 } }])
  })

  it('lists resources with what the templates list, and reads them', async () => {
    const { resources } = (await client.request('resources/list')).result
    assert.deepEqual(resources, [
      { uri: 'file:///readme.md', name: 'readme' },
      { uri: 'conf://app', name: 'conf', description: 'Settings', mimeType: 'application/json' },
      { uri: 'boom://x', name: 'boom', title: 'Boom' },
      { description: 'Items', mimeType: 'text/plain', uri: 'item://a/1', name: 'a1' },
      { description: 'own', mimeType: 'text/plain', uri: 'item://b/2', name: 'b2' }
    ])
    assert.deepEqual((await client.request('resources/templates/list')).result.resourceTemplates,
      [{ name: 'item', uriTemplate: 'item://{kind}/{id}', description: 'Items', mimeType: 'text/plain' }])
    const read = async uri => client.request('resources/read', { uri })
    assert.deepEqual((await read('item://x/9')).result.contents, [{ uri: 'item://x/9', text: 'x/9' }])
    assert.deepEqual((await read('nope://x')).error, { code: -32602, message: 'MCP error -32602: Resource nope://x not found' })
    assert.deepEqual((await read('boom://x')).error, { code: -32603, message: 'read failed' })
  })

  it('lists and gets prompts, and completes', async () => {
    assert.deepEqual((await client.request('prompts/list')).result.prompts, [
      { name: 'plain' },
      { name: 'args', description: 'With args.', arguments: [{ name: 'topic', description: 'the topic', required: true }, { name: 'tone', required: false }] },
      { name: 'reg', title: 'Registered', description: 'registered', arguments: [{ name: 'x', required: true }] }
    ])
    const get = async (name, args) => client.request('prompts/get', { name, arguments: args })
    assert.equal((await get('args', { topic: 't' })).result.messages[0].content.text, 't/undefined')
    assert.match((await get('args', {})).error.message, /^MCP error -32602: Invalid arguments for prompt args: /)
    assert.deepEqual((await get('zzz', {})).error, { code: -32602, message: 'MCP error -32602: Prompt zzz not found' })
    assert.deepEqual((await get('reg', { x: 'throw' })).error, { code: -32603, message: 'prompt failed' })
    const complete = await client.request('completion/complete',
      { ref: { type: 'ref/resource', uri: 'item://{kind}/{id}' }, argument: { name: 'kind', value: 'a' } })
    assert.deepEqual(complete.result, { completion: { values: ['apple', 'avocado'], total: 2, hasMore: false } })
    const none = await client.request('completion/complete',
      { ref: { type: 'ref/prompt', name: 'args' }, argument: { name: 'topic', value: '' } })
    assert.deepEqual(none.result, { completion: { values: [], hasMore: false } })
  })
})

describe('McpServer of SDK 2.x (test/fixtures/sdk-v2.mjs)', () => {
  let client
  const call = (name, args) => client.request('tools/call', { name, arguments: args })
  before(async () => {
    client = new StdioClient(fixture('sdk-v2.mjs'))
    await client.request('initialize', CLIENT)
    client.notify('notifications/initialized')
  })
  after(() => client.end())

  it('lists tools with draft 2020-12 schemas and no execution block', async () => {
    const { tools } = (await client.request('tools/list')).result
    assert.deepEqual(tools.map(t => t.name), ['zeta', 'alpha', 'out', 'badout', 'coded', 'log'])
    assert.deepEqual(tools[0], { name: 'zeta', description: 'No arguments.', inputSchema: { type: 'object', properties: {} } })
    assert.equal(tools[1].inputSchema.$schema, 'https://json-schema.org/draft/2020-12/schema')
    assert.deepEqual(tools[1].inputSchema.required, ['q'])
    assert.deepEqual(tools[1]._meta, { k: 'v' })
  })

  it('answers an unknown tool with the JSON-RPC error, other failures with isError', async () => {
    assert.equal(text(await call('alpha', { q: 'x', n: 3 })), 'x:3:a:number:object')
    assert.deepEqual((await call('nope', {})).error, { code: -32602, message: 'Tool nope not found' })
    const invalid = await call('alpha', { q: '' })
    assert.equal(invalid.result.isError, true)
    assert.match(text(invalid), /^Input validation error: Invalid arguments for tool alpha: q: /)
    assert.deepEqual((await call('coded', { c: -32000 })).result, { content: [{ type: 'text', text: 'coded failure' }], isError: true })
  })

  it('adds the text of structured content when the tool gave no content', async () => {
    assert.deepEqual((await call('out', { s: 'abc' })).result,
      { structuredContent: { len: 3 }, content: [{ type: 'text', text: '{"len":3}' }] })
  })

  it('answers a missing resource with ResourceNotFoundError and completes prompt arguments', async () => {
    const read = await client.request('resources/read', { uri: 'nope://x' })
    assert.deepEqual(read.error, { code: -32602, message: 'Resource not found: nope://x', data: { uri: 'nope://x' } })
    assert.deepEqual((await client.request('prompts/list')).result.prompts[1], {
      name: 'args',
      title: 'Args',
      arguments: [{ name: 'topic', required: true, description: 'the topic' }, { name: 'lang', required: true }, { name: 'tone', required: false }]
    })
    const complete = await client.request('completion/complete',
      { ref: { type: 'ref/prompt', name: 'args' }, argument: { name: 'lang', value: 'js' } })
    assert.deepEqual(complete.result, { completion: { values: ['js', 'json'], total: 2, hasMore: false } })
  })
})

describe('the SDK names', () => {
  it('exports the 1.x and 2.x names the surveyed servers import', () => {
    for (const name of ['CallToolRequestSchema', 'ListToolsRequestSchema', 'ListResourcesRequestSchema',
      'ListResourceTemplatesRequestSchema', 'ReadResourceRequestSchema', 'ListPromptsRequestSchema', 'ListRootsRequestSchema',
      'InitializeRequestSchema', 'LoggingMessageNotificationSchema', 'ErrorCode', 'McpError', 'LATEST_PROTOCOL_VERSION',
      'SUPPORTED_PROTOCOL_VERSIONS', 'StdioServerTransport', 'Server', 'McpServer', 'ResourceTemplate', 'completable']) {
      assert.notEqual(v1[name], undefined, name)
    }
    for (const name of ['McpServer', 'ResourceTemplate', 'Server', 'ProtocolError', 'ProtocolErrorCode', 'ResourceNotFoundError',
      'WebStandardStreamableHTTPServerTransport', 'NodeStreamableHTTPServerTransport', 'StdioServerTransport', 'serveStdio',
      'isInitializeRequest', 'LATEST_PROTOCOL_VERSION', 'completable', 'createMcpHandler', 'toNodeHandler']) {
      assert.notEqual(v2[name], undefined, name)
    }
    assert.equal(v2.CLIENT_INFO_META_KEY, 'io.modelcontextprotocol/clientInfo')
    assert.throws(() => v2.createMcpHandler(() => {}), /the tower-mcp engine listens itself/)
    assert.equal(v1.CallToolRequestSchema.shape.method.value, 'tools/call')
    assert.equal(new v1.McpError(v1.ErrorCode.InvalidParams, 'x').message, 'MCP error -32602: x')
    assert.equal(new v2.ProtocolError(-32602, 'x').message, 'x')
  })

  it('projects a hand-made tool result as SDK 2.x does (Server.projectCallToolResult)', () => {
    const server = new v2.Server({ name: 's', version: '1' }, { capabilities: { tools: {} } })
    const plain = { content: [{ type: 'text', text: 'hi' }] }
    assert.equal(server.projectCallToolResult(plain, undefined), plain)
    const object = { content: [], structuredContent: { a: 1 } }
    assert.equal(server.projectCallToolResult(object, undefined), object)
    assert.deepEqual(server.projectCallToolResult({ content: [], structuredContent: [1, 2] }, undefined),
      { content: [{ type: 'text', text: '[1,2]' }], structuredContent: { result: [1, 2] } })
    assert.deepEqual(server.projectCallToolResult(object, { type: 'array' }), { content: [], structuredContent: { result: { a: 1 } } })
    assert.equal(typeof new v2.McpServer({ name: 's', version: '1' }).server.projectCallToolResult, 'function')
  })

  it('refuses a handler for a capability that was not declared, and a second McpServer handler', () => {
    const server = new Server({ name: 's', version: '1' }, { capabilities: { tools: {} } })
    assert.throws(() => server.setRequestHandler(v1.ListPromptsRequestSchema, () => ({ prompts: [] })), /does not support prompts/)
    const mcp = new McpServer({ name: 's', version: '1' })
    mcp.tool('a', () => ({ content: [] }))
    assert.throws(() => mcp.tool('a', () => ({ content: [] })), /Tool a is already registered/)
  })

  it('converts a zod schema with toJsonSchemaCompat (server/zod-json-schema-compat.js)', async () => {
    const { toJsonSchemaCompat } = await import('@tower-mcp/server/sdk/server/zod-json-schema-compat.js')
    const { z } = await import('zod')
    const port = z.union([z.string(), z.number()]).transform(String)
    assert.deepEqual(toJsonSchemaCompat(z.object({ port, q: z.string().optional() }), { pipeStrategy: 'input' }), {
      $schema: 'http://json-schema.org/draft-07/schema#',
      type: 'object',
      properties: { port: { type: ['string', 'number'] }, q: { type: 'string' } },
      required: ['port']
    })
  })

  it('matches and expands URI templates like the SDK', () => {
    const template = new UriTemplate('repo://{owner}/{name}{?ref,path}')
    assert.deepEqual(template.variableNames, ['owner', 'name', 'ref', 'path'])
    assert.deepEqual(template.match('repo://a/b?ref=main&path=x'), { owner: 'a', name: 'b', ref: 'main', path: 'x' })
    assert.equal(template.match('other://a/b'), null)
    assert.equal(template.expand({ owner: 'a', name: 'b c', ref: 'main' }), 'repo://a/b%20c?ref=main')
    assert.equal(new ResourceTemplate('x://{id}', { list: undefined }).uriTemplate.toString(), 'x://{id}')
  })
})

describe('an SDK server over streamable HTTP', () => {
  it('serves where the transport says, updates lists while serving and stops with close()', async () => {
    const server = new McpServer({ name: 'http', version: '1.0.0' })
    const first = server.tool('first', () => ({ content: [{ type: 'text', text: '1' }] }))
    const transport = new StreamableHTTPServerTransport({ port: 0, sessionIdGenerator: undefined })
    await server.connect(transport)
    try {
      assert.equal(server.isConnected(), true)
      const client = new HttpClient(transport.url)
      const init = await client.initialize()
      assert.deepEqual(init.result.capabilities, { tools: { listChanged: true } })
      const names = async () => (await client.request('tools/list')).result.tools.map(t => t.name)
      assert.deepEqual(await names(), ['first'])
      server.registerTool('second', { description: 'added while serving' }, () => ({ content: [] }))
      assert.deepEqual(await names(), ['first', 'second'])
      first.disable()
      assert.deepEqual(await names(), ['second'])
      const gone = await client.request('tools/call', { name: 'first', arguments: {} })
      assert.equal(gone.result.content[0].text, 'MCP error -32602: Tool first disabled')
      await assert.rejects(transport.handleRequest(), /the tower-mcp engine listens itself/)
    } finally {
      await server.close()
    }
    assert.equal(server.isConnected(), false)
  })

  it('answers initialize from supportedProtocolVersions, as an older SDK does', async () => {
    // SDK 1.0.1 knows these two: the requested one if listed, else its latest.
    const server = new Server({ name: 'old', version: '1.0.0' },
      { capabilities: { tools: {} }, supportedProtocolVersions: ['2024-11-05', '2024-10-07'] })
    const transport = new StreamableHTTPServerTransport({ port: 0 })
    await server.connect(transport)
    try {
      const ask = async protocolVersion => (await new HttpClient(transport.url)
        .request('initialize', { ...CLIENT, protocolVersion })).result.protocolVersion
      assert.equal(await ask('2025-11-25'), '2024-11-05')
      assert.equal(await ask('2024-10-07'), '2024-10-07')
    } finally {
      await server.close()
    }
  })
})

describe('annotation members the protocol does not name (test/fixtures/annotations-extra.mjs)', () => {
  const start = async mode => {
    const client = new StdioClient(fixture('annotations-extra.mjs'), [mode])
    await client.request('initialize', CLIENT)
    client.notify('notifications/initialized')
    return client
  }

  it('are listed by an SDK server over stdio, and nothing else changes', async () => {
    const client = await start('sdk')
    try {
      const listed = (await client.request('tools/list')).result
      assert.deepEqual(listed.tools.slice(0, 3), [
        { name: 'click', description: 'Click.', inputSchema: { type: 'object', properties: {} }, annotations: { readOnlyHint: false, category: 'input' } },
        { name: 'plain', inputSchema: { type: 'object', properties: {} }, annotations: { readOnlyHint: true } },
        { name: 'trace', inputSchema: { type: 'object', properties: {} }, annotations: { category: 'performance', conditions: ['a', 'b'] }, _meta: { mine: true } }
      ])
      assert.equal(JSON.stringify(listed).includes('io.tower-mcp'), false)
      const big = await client.request('tools/call', { name: 'big', arguments: {} })
      assert.equal(text(big).length, 1 << 20)
      assert.equal(text(await client.request('tools/call', { name: 'click', arguments: {} })), 'done')
    } finally {
      await client.end()
    }
  })

  for (const mode of ['native', 'native-plain']) {
    it(`are listed for tools registered with annotationsExtra, page by page (${mode})`, async () => {
      const client = await start(mode)
      try {
        const first = (await client.request('tools/list')).result
        assert.deepEqual(first.tools.map(t => [t.name, t.annotations, t._meta]), [
          ['click', { readOnlyHint: false, category: 'input' }, undefined],
          ['plain', { readOnlyHint: true }, undefined]
        ])
        const second = (await client.request('tools/list', { cursor: first.nextCursor })).result
        assert.deepEqual(second.tools.map(t => [t.name, t.annotations, t._meta]), [
          ['trace', { category: 'performance', conditions: ['a', 'b'] }, { mine: true }]
        ])
        assert.equal(text(await client.request('tools/call', { name: 'trace', arguments: {} })), 'done')
      } finally {
        await client.end()
      }
    })
  }

  it('are listed by an SDK server over streamable HTTP', async () => {
    const server = new McpServer({ name: 'http-extras', version: '1.0.0' })
    server.registerTool('click', { annotations: { category: 'input', destructiveHint: true } }, () => ({ content: [] }))
    const transport = new StreamableHTTPServerTransport({ port: 0, sessionIdGenerator: undefined })
    await server.connect(transport)
    try {
      const client = new HttpClient(transport.url)
      await client.initialize()
      const { tools } = (await client.request('tools/list')).result
      assert.deepEqual(tools.map(t => t.annotations), [{ destructiveHint: true, category: 'input' }])
      assert.equal(tools[0]._meta, undefined)
    } finally {
      await server.close()
    }
  })
})

describe('serveStdio and server-kept subscriptions of SDK 2.x (test/fixtures/sdk-v2-serve.mjs)', () => {
  it('hands the factory its era, returns the handle at once, and sends updates for the URIs the server keeps', async () => {
    const client = new StdioClient(fixture('sdk-v2-serve.mjs'))
    const init = await client.request('initialize', CLIENT)
    assert.equal(init.result.capabilities.resources.subscribe, true)
    client.notify('notifications/initialized')
    assert.equal((await client.request('resources/read', { uri: 'doc://one' })).result.contents[0].text, 'legacy')
    const updates = () => client.notifications.filter(m => m.method === 'notifications/resources/updated').map(m => m.params.uri)
    // On stdio a notification travels on the engine's own channel and can be
    // written just after the answer of the call that sent it (seen on Windows),
    // so wait for the count instead of relying on the order.
    const settled = async (count) => {
      for (let i = 0; i < 200 && updates().length < count; i++) await new Promise(r => setTimeout(r, 10))
      return updates()
    }
    assert.equal(text(await client.request('tools/call', { name: 'touch', arguments: {} })), 'function:0')
    assert.deepEqual(updates(), [])
    // The second URI is no resource of the server: the SDK does not check, the handler decides.
    assert.deepEqual((await client.request('resources/subscribe', { uri: 'doc://one' })).result, {})
    assert.deepEqual((await client.request('resources/subscribe', { uri: 'other://two' })).result, {})
    assert.equal(text(await client.request('tools/call', { name: 'touch', arguments: {} })), 'function:2')
    assert.deepEqual(await settled(2), ['doc://one', 'other://two'])
    assert.deepEqual((await client.request('resources/unsubscribe', { uri: 'doc://one' })).result, {})
    assert.equal(text(await client.request('tools/call', { name: 'touch', arguments: {} })), 'function:1')
    assert.deepEqual(await settled(3), ['doc://one', 'other://two', 'other://two'])
    assert.equal(await client.end(), 0)
  })
})

describe('multi-round-trip tools of SDK 2.x for a 2025 client (test/fixtures/sdk-v2-mrtr.mjs)', () => {
  // Answers the server's next request of `method`; resolves to that request.
  const answer = async (client, method, result) => {
    for (let i = 0; i < 200; i++) {
      const at = client.notifications.findIndex(m => m.method === method && m.id !== undefined)
      if (at >= 0) {
        const [request] = client.notifications.splice(at, 1)
        client.send({ jsonrpc: '2.0', id: request.id, result })
        return request
      }
      await new Promise(resolve => setTimeout(resolve, 10))
    }
    throw new Error(`the server did not send ${method}`)
  }

  it('asks the client itself, as the SDK does, and calls the handler again with the answer', async () => {
    const client = new StdioClient(fixture('sdk-v2-mrtr.mjs'))
    await client.request('initialize', CLIENT)
    client.notify('notifications/initialized')
    // The SDK's first request (id 0) carries no params at all.
    const roots = await answer(client, 'roots/list', { roots: [] })
    assert.equal('params' in roots, false)

    const accepted = client.request('tools/call', { name: 'remove', arguments: { what: 'a.txt' } })
    const asked = await answer(client, 'elicitation/create', { action: 'accept', content: { confirm: true } })
    // The second request of the server: the SDK gives it its id as progress token.
    assert.deepEqual(asked.params, {
      message: 'Remove a.txt?',
      mode: 'form',
      requestedSchema: {
        $schema: 'https://json-schema.org/draft/2020-12/schema',
        type: 'object',
        properties: { confirm: { type: 'boolean', description: 'Really?' } },
        required: ['confirm']
      },
      _meta: { progressToken: 1 }
    })
    assert.deepEqual((await accepted).result, { content: [{ type: 'text', text: 'removed a.txt' }], structuredContent: { removed: 'a.txt' } })

    const declined = client.request('tools/call', { name: 'remove', arguments: { what: 'b.txt' } })
    await answer(client, 'elicitation/create', { action: 'decline' })
    assert.deepEqual((await declined).result, { content: [{ type: 'text', text: 'kept b.txt: decline' }], isError: true })

    const endless = await client.request('tools/call', { name: 'forever', arguments: {} })
    assert.equal(endless.result.isError, true)
    assert.equal(text(endless), "Multi-round-trip request 'tools/call' still required input after 8 rounds (inputRequired.maxRounds)")
    assert.equal(await client.end(), 0)
  })

  it('does not ask a client that declared no elicitation', async () => {
    const client = new StdioClient(fixture('sdk-v2-mrtr.mjs'))
    await client.request('initialize', { ...CLIENT, capabilities: {} })
    client.notify('notifications/initialized')
    const reply = await client.request('tools/call', { name: 'remove', arguments: { what: 'a.txt' } })
    assert.equal(reply.result.isError, true)
    assert.equal(text(reply), "Cannot request input 'ok' (elicitation/create): the client on this 2025-era connection did not declare the required capability")
    assert.equal(await client.end(), 0)
  })
})

describe('what SDK 2.x does not list of a resource (test/fixtures/sdk-v2-cachehint.mjs)', () => {
  it('keeps cacheHint and scopeChallenge out of the lists', async () => {
    const client = new StdioClient(fixture('sdk-v2-cachehint.mjs'))
    await client.request('initialize', CLIENT)
    client.notify('notifications/initialized')
    const listed = await client.request('resources/list', {})
    assert.deepEqual(listed.result.resources, [{ uri: 'memo://one', name: 'one', title: 'One' }])
    const templates = await client.request('resources/templates/list', {})
    assert.deepEqual(templates.result.resourceTemplates, [{ name: 'any', title: 'Any', uriTemplate: 'memo://any/{key}' }])
    assert.equal(await client.end(), 0)
  })
})

// The replay harness on the sample server: the original runs on the official
// SDK, the port is the same file with three imports changed. Needs python3
// and `npm install` in both directories (git-ignored), so it is skipped
// where those are missing.
describe('bindings/ports/replay check-port on test/port-sample', () => {
  const replay = join(root, '../ports/replay/replay.py')
  const ready = existsSync(join(root, '../ports/replay/samples/node/node_modules')) &&
    existsSync(join(root, 'test/port-sample/node_modules')) &&
    spawnSync('python3', ['--version']).status === 0
  it('passes with no hand-written rule', { skip: ready ? false : 'needs python3 and npm install in the sample directories' }, () => {
    const run = spawnSync('python3', [replay, 'check-port', join(root, 'test/port-sample')], { encoding: 'utf8' })
    assert.equal(run.status, 0, run.stdout + run.stderr)
    assert.match(run.stdout, /PASS: 35\/35 requests match/)
  })
})
