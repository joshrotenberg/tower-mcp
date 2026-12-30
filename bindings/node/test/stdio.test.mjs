// The examples, driven over stdio with raw newline-delimited JSON-RPC.
import assert from 'node:assert/strict'
import { after, before, describe, it } from 'node:test'
import { fileURLToPath } from 'node:url'
import { example, StdioClient } from './helpers.mjs'

describe('examples/echo.mjs over stdio', () => {
  it('serves, then exits by itself when stdin closes', async () => {
    const client = new StdioClient(example('echo.mjs'))
    const init = await client.initialize()
    assert.equal(init.result.serverInfo.name, 'echo')
    const list = await client.request('tools/list')
    assert.deepEqual(list.result.tools.map(t => t.name), ['echo'])
    const call = await client.request('tools/call', { name: 'echo', arguments: { text: 'over stdio' } })
    assert.deepEqual(call.result, { content: [{ type: 'text', text: 'over stdio' }] })
    assert.equal(await client.end(), 0)
  })
})

describe('examples/demo.mjs over stdio', () => {
  let client
  before(async () => {
    client = new StdioClient(example('demo.mjs'))
    await client.initialize()
  })
  after(() => client.end())

  it('calls tools: ok, error, invalid arguments', async () => {
    const ok = await client.request('tools/call', { name: 'add', arguments: { a: 20, b: 22 } })
    assert.equal(ok.result.content[0].text, '42')
    const failed = await client.request('tools/call', { name: 'fail', arguments: { reason: 'nope' } })
    assert.equal(failed.result.isError, true)
    assert.equal(failed.result.content[0].text, 'nope')
    const invalid = await client.request('tools/call', { name: 'add', arguments: { a: 'x' } })
    assert.equal(invalid.result.isError, true)
    const structured = await client.request('tools/call', { name: 'stats', arguments: { values: [2, 3] } })
    assert.deepEqual(structured.result.structuredContent, { count: 2, sum: 5 })
  })

  it('reads resources, templates and prompts', async () => {
    const resource = await client.request('resources/read', { uri: 'config://app' })
    assert.equal(resource.result.contents[0].text, '{"debug":false}')
    const template = await client.request('resources/read', { uri: 'users://grace/profile' })
    assert.equal(template.result.contents[0].text, 'profile of grace')
    const prompt = await client.request('prompts/get', { name: 'review', arguments: { code: 'y', style: 'kind' } })
    assert.equal(prompt.result.messages[0].content.text, 'Review this code in a kind style:\ny')
  })

  it('sends progress notifications before the result', async () => {
    client.notifications.length = 0
    const written = []
    const keep = line => { if (line.includes('notifications/progress')) written.push(line) }
    client.lines.on('line', keep)
    const reply = await client.request('tools/call', {
      name: 'slow_count',
      arguments: { n: 3, delayMs: 10 },
      _meta: { progressToken: 7 }
    })
    client.lines.off('line', keep)
    assert.equal(reply.result.content[0].text, 'counted to 3')
    const progress = client.notifications.filter(m => m.method === 'notifications/progress')
    assert.deepEqual(progress.map(m => m.params.progress), [1, 2, 3])
    assert.equal(progress[0].params.progressToken, 7)
    // As JSON.stringify writes a number: `1`, not the engine's `1.0`.
    assert.deepEqual(written.map(line => line.slice(line.indexOf('"params":'))), [1, 2, 3].map(step =>
      `"params":{"progressToken":7,"progress":${step},"total":3,"message":"step ${step}"}}`))
  })

  it('writes a progress value that is not whole as it is', async () => {
    const client = new StdioClient(fileURLToPath(new URL('./fixtures/progress-numbers.mjs', import.meta.url)))
    const written = []
    client.lines.on('line', line => { if (line.includes('notifications/progress')) written.push(line) })
    await client.initialize()
    const reply = await client.request('tools/call', { name: 'report', arguments: {}, _meta: { progressToken: 'p' } })
    // The method as text in a result is no notification: it is left alone.
    assert.equal(reply.result.content[0].text, '"method":"notifications/progress","params":{"progress":5.0}')
    assert.deepEqual(written.slice(0, 3).map(line => line.slice(line.indexOf('"progress":'))), [
      '"progress":0.5,"total":1}}',
      '"progress":5,"total":10}}',
      '"progress":2.5}}'
    ])
    assert.equal(await client.end(), 0)
  })

  it('stops the handler when the client cancels', async () => {
    client.notifications.length = 0
    const started = Date.now()
    const id = client.id + 1
    const pending = client.request('tools/call', {
      name: 'slow_count',
      arguments: { n: 200, delayMs: 50 },
      _meta: { progressToken: 8 }
    }, 1000).then(reply => ({ reply }), error => ({ error }))
    await new Promise(resolve => setTimeout(resolve, 180))
    client.notify('notifications/cancelled', { requestId: id, reason: 'test' })
    const { reply } = await pending
    // A cancelled request needs no reply; if one comes it is not a success.
    if (reply) assert.ok(reply.error || reply.result.isError, JSON.stringify(reply))
    assert.ok(Date.now() - started < 3000)
    const steps = client.notifications.filter(m => m.method === 'notifications/progress').length
    await new Promise(resolve => setTimeout(resolve, 300))
    assert.equal(client.notifications.filter(m => m.method === 'notifications/progress').length, steps,
      'the handler kept reporting progress after the cancel')
    assert.ok(steps >= 1 && steps < 20, `${steps} progress notifications`)
    const next = await client.request('tools/call', { name: 'add', arguments: { a: 1 } })
    assert.equal(next.result.content[0].text, '2')
  })
})

describe('stdio pipes that Node made non-blocking (test/fixtures/stdio-nonblocking.mjs)', () => {
  it('waits for input that comes late and writes an answer larger than the pipe', async () => {
    const client = new StdioClient(fileURLToPath(new URL('./fixtures/stdio-nonblocking.mjs', import.meta.url)))
    await new Promise(resolve => setTimeout(resolve, 300))
    const init = await client.initialize()
    assert.equal(init.result.serverInfo.name, 'nonblocking')
    // Not reading for a while lets the pipe fill up.
    client.child.stdout.pause()
    const call = client.request('tools/call', { name: 'big', arguments: {} })
    await new Promise(resolve => setTimeout(resolve, 300))
    client.child.stdout.resume()
    assert.equal((await call).result.content[0].text.length, 1 << 20)
    assert.equal(await client.end(), 0)
  })
})

describe('handlers start in the order their requests were read (test/fixtures/stdio-order.mjs)', () => {
  // The official SDK starts the handler of each message as it reads it, so a
  // client that writes several requests at once has them started in that
  // order. The engine runs each request on a task of its own.
  for (const surface of ['native', 'mcp', 'low', 'v2']) {
    it(`${surface}: twelve calls written in one chunk, ten times over`, async () => {
      const script = fileURLToPath(new URL('./fixtures/stdio-order.mjs', import.meta.url))
      const expected = Array.from({ length: 12 }, (_, n) => n)
      for (let round = 0; round < 10; round++) {
        const client = new StdioClient(script, [surface])
        await client.initialize()
        const replies = expected.map(n => new Promise(resolve => client.waiting.set(100 + n, resolve)))
        client.child.stdin.write(expected.map(n => JSON.stringify({
          jsonrpc: '2.0', id: 100 + n, method: 'tools/call', params: { name: 'mark', arguments: { n } }
        }) + '\n').join(''))
        const orders = (await Promise.all(replies)).map(reply => JSON.parse(reply.result.content[0].text))
        // Each answer lists the calls started so far; the longest has them all.
        const order = orders.reduce((a, b) => (b.length > a.length ? b : a))
        assert.deepEqual(order, expected, `round ${round}`)
        assert.equal(await client.end(), 0)
      }
    })
  }

  it('a request that never reaches a handler does not hold up the next one for long', async () => {
    const script = fileURLToPath(new URL('./fixtures/stdio-order.mjs', import.meta.url))
    const client = new StdioClient(script, ['low'])
    await client.initialize()
    const began = Date.now()
    const replies = [1, 2, 3, 4].map(n => new Promise(resolve => client.waiting.set(200 + n, resolve)))
    // Answered by the engine itself (ping, an unknown method), then a call.
    client.child.stdin.write([
      { jsonrpc: '2.0', id: 201, method: 'ping' },
      { jsonrpc: '2.0', id: 202, method: 'no/such/method' },
      { jsonrpc: '2.0', id: 203, method: 'ping' },
      { jsonrpc: '2.0', id: 204, method: 'tools/call', params: { name: 'mark', arguments: { n: 1 } } }
    ].map(m => JSON.stringify(m) + '\n').join(''))
    const [, unknown, , call] = await Promise.all(replies)
    assert.equal(unknown.error.code, -32601)
    assert.equal(call.result.content[0].text, '[1]')
    assert.ok(Date.now() - began < 150, `took ${Date.now() - began} ms`)
    assert.equal(await client.end(), 0)
  })
})
