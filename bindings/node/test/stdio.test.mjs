// The examples, driven over stdio with raw newline-delimited JSON-RPC.
import assert from 'node:assert/strict'
import { after, before, describe, it } from 'node:test'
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
    const reply = await client.request('tools/call', {
      name: 'slow_count',
      arguments: { n: 3, delayMs: 10 },
      _meta: { progressToken: 7 }
    })
    assert.equal(reply.result.content[0].text, 'counted to 3')
    const progress = client.notifications.filter(m => m.method === 'notifications/progress')
    assert.deepEqual(progress.map(m => m.params.progress), [1, 2, 3])
    assert.equal(progress[0].params.progressToken, 7)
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
    const client = new StdioClient(new URL('./fixtures/stdio-nonblocking.mjs', import.meta.url).pathname)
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
