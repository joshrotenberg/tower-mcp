// What a handler returns and what goes out, per SDK surface. The official
// SDKs check the result of `tools/call` only (1.24 and later; 2.x) and send
// every other result as the handler made it, complete or not. Each answer is
// compared with what the SDK itself gave for the same handler
// (test/fixtures/sdk-results.recorded.json).
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { after, before, describe, it } from 'node:test'
import { join } from 'node:path'
import { StdioClient, root, spawnHttp } from './helpers.mjs'
import { tool, read, prompt } from './fixtures/sdk-results-shapes.mjs'

const fixture = join(root, 'test/fixtures/sdk-results.mjs')
const recorded = JSON.parse(readFileSync(join(root, 'test/fixtures/sdk-results.recorded.json'), 'utf8'))
const CLIENT = { capabilities: {}, clientInfo: { name: 'raw-test-client', version: '1.0.0' } }
const answer = message => message.error ? { error: message.error } : { result: message.result }

async function everything (client) {
  const got = {}
  for (const name in tool) got[`tool:${name}`] = answer(await client.request('tools/call', { name, arguments: {} }))
  for (const name in read) got[`read:${name}`] = answer(await client.request('resources/read', { uri: `p://${name}` }))
  for (const name in prompt) got[`prompt:${name}`] = answer(await client.request('prompts/get', { name }))
  return got
}

const SURFACES = [
  ['v1-legacy', 'sdk-1.0.1 Server', '2024-11-05'],
  ['v1-server', 'sdk-1.32.3 Server', '2025-06-18'],
  ['v1-mcp', 'sdk-1.32.3 McpServer', '2025-06-18'],
  ['v2-server', 'server-2.6.0 Server', '2025-06-18'],
  ['v2-mcp', 'server-2.6.0 McpServer', '2025-06-18']
]

for (const [surface, sdk, protocolVersion] of SURFACES) {
  describe(`handler results on ${surface} are answered as ${sdk} answers them`, () => {
    let client
    let got
    before(async () => {
      client = new StdioClient(fixture, [surface])
      await client.request('initialize', { ...CLIENT, protocolVersion })
      client.notify('notifications/initialized')
      got = await everything(client)
    })
    after(() => client.end())

    const expected = { ...recorded[sdk] }
    if (surface === 'v1-legacy') {
      // SDK 1.0.1 writes a response without `result` for a handler that
      // returned undefined. The engine always writes the member.
      assert.deepEqual(expected['tool:undef'], {})
      expected['tool:undef'] = { result: null }
    }
    for (const name of Object.keys(expected)) {
      it(name, () => assert.deepEqual(got[name], expected[name]))
    }
  })
}

describe('a result with a member missing is sent, not refused', () => {
  // The reference PostgreSQL server (SDK 1.0.1) answers `select 1; select 2`
  // with a text block whose text is `JSON.stringify(undefined)`.
  it('over stdio, on the surface of an SDK that does not check results', async () => {
    const client = new StdioClient(fixture, ['v1-legacy'])
    try {
      await client.request('initialize', { ...CLIENT, protocolVersion: '2024-11-05' })
      client.notify('notifications/initialized')
      const call = await client.request('tools/call', { name: 'missing_text', arguments: {} })
      assert.deepEqual(call, { jsonrpc: '2.0', id: call.id, result: { content: [{ type: 'text' }], isError: false } })
    } finally {
      await client.end()
    }
  })

  it('over HTTP, with members the engine has no field for', async () => {
    const server = await spawnHttp(fixture, 8801, ['v1-server'])
    try {
      const { client } = server
      assert.deepEqual((await client.request('resources/read', { uri: 'p://missing_text' })).result,
        { contents: [{ uri: 'p://a', mimeType: 'application/json' }] })
      assert.deepEqual((await client.request('resources/read', { uri: 'p://extra' })).result,
        { contents: [{ uri: 'p://a', text: 'x', extra: 1 }], bar: 1 })
      assert.deepEqual((await client.request('prompts/get', { name: 'extra' })).result,
        { description: 'd', messages: [{ role: 'user', content: { type: 'text', text: 'x', extra: 1 }, more: 2 }], bar: 3 })
      assert.deepEqual((await client.request('prompts/get', { name: 'null' })).result, null)
      // `tools/call` is the one result this SDK parses: unknown members of a block go, the rest stays.
      assert.deepEqual((await client.request('tools/call', { name: 'extra', arguments: {} })).result,
        { content: [{ type: 'text', text: 'x', annotations: { audience: ['user'] }, _meta: { a: 1 } }], bar: 2 })
      const refused = await client.request('tools/call', { name: 'missing_text', arguments: {} })
      assert.equal(refused.error.code, -32602)
      assert.match(refused.error.message, /^MCP error -32602: Invalid tools\/call result: /)
    } finally {
      await server.stop()
    }
  })

  it('lists go out as the handler wrote them', async () => {
    const client = new StdioClient(fixture, ['v1-lists'])
    try {
      await client.request('initialize', { ...CLIENT, protocolVersion: '2025-06-18' })
      client.notify('notifications/initialized')
      for (const method of ['tools/list', 'resources/list', 'resources/templates/list', 'prompts/list']) {
        assert.deepEqual(answer(await client.request(method, {})), recorded['sdk-1.32.3 Server lists'][method], method)
      }
    } finally {
      await client.end()
    }
  })
})

describe('the tools/call result check without zod', () => {
  const { callToolResult } = createRequire(import.meta.url)('../sdk-results.js')

  it('returns a well-formed result itself, not a copy', () => {
    for (const result of [tool.ok(), tool.audio_ok(), tool.meta_obj(), { content: [{ type: 'resource', resource: { uri: 'a:b', blob: 'AAAA' } }], isError: true }]) {
      assert.equal(callToolResult(result, false, false), result)
    }
  })

  it('drops what the schema does not have, at every level, and keeps the rest of the result', () => {
    const link = { type: 'resource_link', name: 'n', uri: 'a:b', size: 3, icons: [{ src: 's', theme: 'dark', x: 1 }], annotations: { priority: 0.5, y: 2 }, _meta: { any: [1] }, z: 3 }
    assert.deepEqual(callToolResult({ content: [link], other: { kept: true } }, false, false), {
      content: [{ type: 'resource_link', name: 'n', uri: 'a:b', size: 3, icons: [{ src: 's', theme: 'dark' }], annotations: { priority: 0.5 }, _meta: { any: [1] } }],
      other: { kept: true }
    })
    // A resource with both members is text contents: the first of the two that fits.
    assert.deepEqual(callToolResult({ content: [{ type: 'resource', resource: { uri: 'a:b', text: 't', blob: 'AAAA' } }] }, false, false),
      { content: [{ type: 'resource', resource: { uri: 'a:b', text: 't' } }] })
  })

  it('2.x leaves a result of another family without content, which the schema then refuses', () => {
    assert.deepEqual(callToolResult({ structuredContent: { a: 1 } }, true, false), { structuredContent: { a: 1 }, content: [] })
    assert.throws(() => callToolResult({ requestState: 's' }, true, false), /^Error: Invalid tools\/call result: /)
    assert.deepEqual(callToolResult({ requestState: 's' }, false, false), { requestState: 's', content: [] })
  })

  it('2026-07-28 carries any value as structured content', () => {
    assert.throws(() => callToolResult({ content: [], structuredContent: [1] }, true, false), /structuredContent/)
    assert.deepEqual(callToolResult({ content: [], structuredContent: [1] }, true, true), { content: [], structuredContent: [1] })
  })
})
