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
  before(async () => {
    client = new StdioClient(fixture('sdk-low.mjs'))
    client.lines.on('line', line => {
      const message = JSON.parse(line)
      if (message.method === 'elicitation/create') {
        client.send({ jsonrpc: '2.0', id: message.id, result: { action: 'accept', content: { ok: true } } })
      } else if (message.method === 'roots/list') {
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
      'isInitializeRequest', 'LATEST_PROTOCOL_VERSION', 'completable']) {
      assert.notEqual(v2[name], undefined, name)
    }
    assert.equal(v1.CallToolRequestSchema.shape.method.value, 'tools/call')
    assert.equal(new v1.McpError(v1.ErrorCode.InvalidParams, 'x').message, 'MCP error -32602: x')
    assert.equal(new v2.ProtocolError(-32602, 'x').message, 'x')
  })

  it('refuses a handler for a capability that was not declared, and a second McpServer handler', () => {
    const server = new Server({ name: 's', version: '1' }, { capabilities: { tools: {} } })
    assert.throws(() => server.setRequestHandler(v1.ListPromptsRequestSchema, () => ({ prompts: [] })), /does not support prompts/)
    const mcp = new McpServer({ name: 's', version: '1' })
    mcp.tool('a', () => ({ content: [] }))
    assert.throws(() => mcp.tool('a', () => ({ content: [] })), /Tool a is already registered/)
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
