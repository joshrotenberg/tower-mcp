// A small tour: sync and async tools, progress, a resource, a template, a prompt.
//   node examples/demo.mjs [http|stdio] [port]
import { setTimeout as sleep } from 'node:timers/promises'
import { Server, ToolError, McpError, ErrorCode } from '@tower-mcp/server'

const server = new Server({ name: 'demo', version: '0.1.0', instructions: 'A demo of tower-mcp for Node.' })

const number = { type: 'number' }

server.tool('add', {
  description: 'Add two numbers.',
  inputSchema: { type: 'object', properties: { a: number, b: { ...number, default: 1 } }, required: ['a'] }
}, ({ a, b = 1 }) => String(a + b))

server.tool('slow_count', {
  description: 'Count to n, reporting progress. Stops when the client cancels.',
  inputSchema: { type: 'object', properties: { n: { type: 'integer' }, delayMs: { type: 'integer' } }, required: ['n'] }
}, async ({ n, delayMs = 50 }, ctx) => {
  for (let i = 0; i < n; i++) {
    await sleep(delayMs, undefined, { signal: ctx.signal })
    ctx.progress(i + 1, n, `step ${i + 1}`)
  }
  return `counted to ${n}`
})

server.tool('fail', {
  description: 'Always fails.',
  inputSchema: { type: 'object', properties: { reason: { type: 'string' } }, required: ['reason'] }
}, ({ reason }) => {
  throw new ToolError(reason)
})

server.tool('forbidden', { description: 'Always answers with a JSON-RPC error.' }, () => {
  throw new McpError(ErrorCode.InvalidRequest, 'not allowed', { why: 'demo' })
})

server.tool('stats', {
  description: 'Structured output.',
  inputSchema: { type: 'object', properties: { values: { type: 'array', items: number } }, required: ['values'] },
  outputSchema: { type: 'object', properties: { count: number, sum: number }, required: ['count', 'sum'] }
}, ({ values }) => ({ count: values.length, sum: values.reduce((a, b) => a + b, 0) }))

server.tool('whoami', { description: 'What the context knows about the request.' }, (args, ctx) => ({
  client: ctx.clientInfo,
  requestId: ctx.requestId,
  cancelled: ctx.isCancelled()
}))

server.resource('config://app', { name: 'config', mimeType: 'application/json' }, () => ({ debug: false }))

server.resource('users://{userId}/profile', { name: 'profile' }, (uri, { userId }) => `profile of ${userId}`)

server.prompt('review', {
  description: 'Ask for a code review.',
  arguments: [{ name: 'code', required: true }, { name: 'style' }]
}, ({ code, style = 'terse' }) => `Review this code in a ${style} style:\n${code}`)

const transport = process.argv[2] || 'http'
const port = Number(process.argv[3] || 8000)
await server.listen({ transport, port })
