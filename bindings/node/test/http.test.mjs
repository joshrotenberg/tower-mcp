// The examples, driven over streamable HTTP with raw JSON-RPC.
import assert from 'node:assert/strict'
import { after, before, describe, it } from 'node:test'
import { example, follow, HttpClient, spawnHttp } from './helpers.mjs'

describe('examples/echo.mjs over HTTP', () => {
  let server
  before(async () => { server = await spawnHttp(example('echo.mjs'), 8110) })
  after(() => server.stop())

  it('initializes with the server info and a session', async () => {
    const client = new HttpClient(server.url)
    const reply = await client.initialize()
    assert.equal(reply.result.serverInfo.name, 'echo')
    assert.equal(reply.result.protocolVersion, '2025-06-18')
    assert.ok(reply.result.capabilities.tools)
    assert.match(client.session, /\S+/)
  })

  it('lists and calls the tool', async () => {
    const { client } = server
    const list = await client.request('tools/list')
    assert.deepEqual(list.result.tools.map(t => t.name), ['echo'])
    assert.deepEqual(list.result.tools[0].inputSchema.required, ['text'])
    const call = await client.request('tools/call', { name: 'echo', arguments: { text: 'héllo ✓' } })
    assert.deepEqual(call.result, { content: [{ type: 'text', text: 'héllo ✓' }] })
  })

  it('answers 64 concurrent calls, each with its own text', async () => {
    const calls = Array.from({ length: 64 }, (_, i) =>
      server.client.request('tools/call', { name: 'echo', arguments: { text: `n${i}` } }))
    const replies = await Promise.all(calls)
    replies.forEach((reply, i) => assert.equal(reply.result.content[0].text, `n${i}`))
  })
})

describe('examples/demo.mjs over HTTP', () => {
  let server, client
  before(async () => {
    server = await spawnHttp(example('demo.mjs'), 8111)
    client = server.client
  })
  after(() => server.stop())

  it('reports instructions and capabilities', async () => {
    const reply = await new HttpClient(server.url).initialize()
    assert.equal(reply.result.instructions, 'A demo of tower-mcp for Node.')
    assert.deepEqual(reply.result.serverInfo, { name: 'demo', version: '0.1.0' })
    for (const capability of ['tools', 'resources', 'prompts']) assert.ok(reply.result.capabilities[capability], capability)
  })

  it('lists tools with their schemas', async () => {
    const { tools } = (await client.request('tools/list')).result
    assert.deepEqual(tools.map(t => t.name).sort(), ['add', 'fail', 'forbidden', 'slow_count', 'stats', 'whoami'])
    const stats = tools.find(t => t.name === 'stats')
    assert.equal(stats.description, 'Structured output.')
    assert.deepEqual(stats.outputSchema.required, ['count', 'sum'])
    assert.deepEqual(tools.find(t => t.name === 'whoami').inputSchema, { type: 'object', properties: {} })
  })

  it('calls a sync tool', async () => {
    const reply = await client.request('tools/call', { name: 'add', arguments: { a: 2, b: 40 } })
    assert.deepEqual(reply.result, { content: [{ type: 'text', text: '42' }] })
    const defaulted = await client.request('tools/call', { name: 'add', arguments: { a: 2 } })
    assert.equal(defaulted.result.content[0].text, '3')
  })

  it('returns structured content for an object', async () => {
    const reply = await client.request('tools/call', { name: 'stats', arguments: { values: [1, 2, 3.5] } })
    assert.deepEqual(reply.result.structuredContent, { count: 3, sum: 6.5 })
    assert.deepEqual(JSON.parse(reply.result.content[0].text), { count: 3, sum: 6.5 })
    assert.equal(reply.result.isError, undefined)
  })

  it('turns a thrown Error into an isError result', async () => {
    const reply = await client.request('tools/call', { name: 'fail', arguments: { reason: 'because' } })
    assert.equal(reply.error, undefined)
    assert.equal(reply.result.isError, true)
    assert.deepEqual(reply.result.content, [{ type: 'text', text: 'because' }])
  })

  // The engine itself turns every failure of a tool into an `isError`
  // result; the binding passes a coded error through as the JSON-RPC error
  // (see bindings/ENGINE_PROPOSALS.md).
  it('reports an error with a numeric code thrown by a tool as that JSON-RPC error', async () => {
    const reply = await client.request('tools/call', { name: 'forbidden', arguments: {} })
    assert.equal(reply.result, undefined)
    assert.equal(reply.error.code, -32600)
    assert.match(reply.error.message, /not allowed/)
    assert.deepEqual(reply.error.data, { why: 'demo' })
  })

  it('rejects arguments that do not match the schema, without calling the handler', async () => {
    const wrongType = await client.request('tools/call', { name: 'add', arguments: { a: 'two' } })
    assert.equal(wrongType.result.isError, true)
    assert.match(wrongType.result.content[0].text, /\/a/)
    const missing = await client.request('tools/call', { name: 'fail', arguments: {} })
    assert.equal(missing.result.isError, true)
    assert.match(missing.result.content[0].text, /reason/)
  })

  it('answers an unknown tool with an error', async () => {
    const reply = await client.request('tools/call', { name: 'nope', arguments: {} })
    assert.ok(reply.error, JSON.stringify(reply))
    assert.equal(typeof reply.error.code, 'number')
  })

  it('exposes the context', async () => {
    const reply = await client.request('tools/call', { name: 'whoami', arguments: {} })
    const seen = reply.result.structuredContent
    assert.deepEqual(seen.client, { name: 'raw-test-client', version: '1.0.0' })
    assert.equal(seen.requestId, reply.id)
    assert.equal(seen.cancelled, false)
  })

  it('lists and reads a resource', async () => {
    const { resources } = (await client.request('resources/list')).result
    assert.deepEqual(resources, [{ uri: 'config://app', name: 'config', mimeType: 'application/json' }])
    const read = await client.request('resources/read', { uri: 'config://app' })
    assert.deepEqual(read.result.contents, [{ uri: 'config://app', mimeType: 'application/json', text: '{"debug":false}' }])
  })

  it('lists and reads a resource template', async () => {
    const { resourceTemplates } = (await client.request('resources/templates/list')).result
    assert.equal(resourceTemplates.length, 1)
    assert.equal(resourceTemplates[0].uriTemplate, 'users://{userId}/profile')
    assert.equal(resourceTemplates[0].name, 'profile')
    const read = await client.request('resources/read', { uri: 'users://ada/profile' })
    assert.equal(read.result.contents.length, 1)
    assert.equal(read.result.contents[0].uri, 'users://ada/profile')
    assert.equal(read.result.contents[0].text, 'profile of ada')
  })

  it('answers an unknown resource with an error', async () => {
    const reply = await client.request('resources/read', { uri: 'nothing://here' })
    assert.ok(reply.error, JSON.stringify(reply))
  })

  it('lists and gets a prompt', async () => {
    const { prompts } = (await client.request('prompts/list')).result
    assert.deepEqual(prompts, [{
      name: 'review',
      description: 'Ask for a code review.',
      arguments: [{ name: 'code', required: true }, { name: 'style', required: false }]
    }])
    const reply = await client.request('prompts/get', { name: 'review', arguments: { code: 'x = 1' } })
    assert.equal(reply.result.description, 'Ask for a code review.')
    assert.deepEqual(reply.result.messages, [
      { role: 'user', content: { type: 'text', text: 'Review this code in a terse style:\nx = 1' } }
    ])
  })

  it('streams progress notifications on the POST response while the tool runs', async () => {
    const own = new HttpClient(server.url)
    await own.initialize()
    // A GET stream is open too: what a call reports still goes to the call's own response.
    const stream = await own.listen()
    try {
      const id = 'count-3'
      const response = await own.post({
        jsonrpc: '2.0',
        id,
        method: 'tools/call',
        params: { name: 'slow_count', arguments: { n: 3, delayMs: 40 }, _meta: { progressToken: 'tok-1' } }
      })
      assert.match(response.headers.get('content-type'), /^text\/event-stream/)
      const answer = follow(response)
      // The first notification arrives while the call is still running.
      await answer.until(m => m.method === 'notifications/progress')
      assert.equal(answer.seen.some(m => m.id === id), false, 'progress is streamed, not held until the result')
      await answer.done
      // As the SDK writes them: whole numbers without a fraction, then the result, last.
      assert.deepEqual(answer.seen.map(m => JSON.stringify(m.params || m.result.content[0].text)), [
        '{"progressToken":"tok-1","progress":1,"total":3,"message":"step 1"}',
        '{"progressToken":"tok-1","progress":2,"total":3,"message":"step 2"}',
        '{"progressToken":"tok-1","progress":3,"total":3,"message":"step 3"}',
        '"counted to 3"'
      ])
      assert.equal(answer.seen[3].id, id)
      assert.deepEqual(stream.seen.filter(m => m.method === 'notifications/progress'), [],
        'nothing is repeated on the GET stream')
    } finally {
      await stream.close()
    }
  })

  it('answers with JSON when the call reports nothing, or the client does not accept SSE', async () => {
    const own = new HttpClient(server.url)
    await own.initialize()
    const quiet = await own.post({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name: 'add', arguments: { a: 1 } } })
    assert.match(quiet.headers.get('content-type'), /^application\/json/)
    assert.equal((await quiet.json()).result.content[0].text, '2')
    // No token: nothing to report against, so nothing is sent.
    const untracked = await own.post({ jsonrpc: '2.0', id: 2, method: 'tools/call', params: { name: 'slow_count', arguments: { n: 2, delayMs: 1 } } })
    assert.match(untracked.headers.get('content-type'), /^application\/json/)
    await untracked.arrayBuffer()
    const jsonOnly = new HttpClient(server.url, { accept: 'application/json', 'mcp-session-id': own.session })
    const stream = await own.listen()
    try {
      const response = await jsonOnly.post({
        jsonrpc: '2.0',
        id: 3,
        method: 'tools/call',
        params: { name: 'slow_count', arguments: { n: 2, delayMs: 1 }, _meta: { progressToken: 'tok-j' } }
      })
      assert.match(response.headers.get('content-type'), /^application\/json/)
      assert.equal((await response.json()).result.content[0].text, 'counted to 2')
      // Such a client still gets them where the engine sends them: the GET stream.
      await stream.until(m => m.method === 'notifications/progress' && m.params.progress === 2)
      // Written there as on the POST response: a whole number has no fraction.
      const written = stream.raw.filter(event => event.includes('notifications/progress'))
      assert.equal(written.length, 2)
      assert.match(written[0], /"params":\{"progressToken":"tok-j","progress":1,"total":2,"message":"step 1"\}/)
      assert.match(written[1], /"progress":2,"total":2,/)
    } finally {
      await stream.close()
    }
  })

  it('stops the handler when the client cancels', async () => {
    const own = new HttpClient(server.url)
    await own.initialize()
    const stream = await own.listen()
    try {
      const id = 'cancel-me'
      const started = Date.now()
      // 200 steps of 50 ms would take 10 s; a cancelled call must end long before.
      const pending = own.post({
        jsonrpc: '2.0',
        id,
        method: 'tools/call',
        params: { name: 'slow_count', arguments: { n: 200, delayMs: 50 }, _meta: { progressToken: 'tok-2' } }
      }).then(response => follow(response))
      const answer = await pending
      await answer.until(m => m.method === 'notifications/progress' && m.params.progress >= 2)
      assert.equal(await own.notify('notifications/cancelled', { requestId: id, reason: 'test' }), 202)
      await answer.done
      const all = answer.seen
      const elapsed = Date.now() - started
      assert.ok(elapsed < 3000, `the call ended after ${elapsed} ms`)
      assert.ok(!all.some(m => m.result && !m.result.isError),
        `no successful result after a cancel: ${JSON.stringify(all)}`)
      // The handler itself stopped: no more progress after the cancel settles.
      await new Promise(resolve => setTimeout(resolve, 250))
      // After the answer its reports have nowhere to go but the session's GET stream.
      const reports = () => answer.seen.concat(stream.seen).filter(m => m.method === 'notifications/progress').length
      const steps = reports()
      await new Promise(resolve => setTimeout(resolve, 250))
      assert.equal(reports(), steps, 'the handler kept reporting progress after the cancel')
      assert.ok(steps < 20, `${steps} progress notifications`)
      // The server is still healthy.
      const next = await own.request('tools/call', { name: 'add', arguments: { a: 1 } })
      assert.equal(next.result.content[0].text, '2')
    } finally {
      await stream.close()
    }
  })
})
