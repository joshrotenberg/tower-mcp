// The benchmark's mixed profile: two tools (one reports progress), a resource
// and a resource template. Same handlers as bench/servers/node_sdk_mixed.mjs.
//   node examples/mixed.mjs [http|stdio] [port]
import { Server } from '@tower-mcp/server'

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms))
const server = new Server({ name: 'mixed' })

server.tool('echo', {
  description: 'Echo the text back.',
  inputSchema: { type: 'object', properties: { text: { type: 'string' } }, required: ['text'] }
}, ({ text }) => text)

server.tool('slow', {
  description: 'Work for a few milliseconds, reporting progress after each step.',
  inputSchema: { type: 'object', properties: { steps: { type: 'integer' } }, required: ['steps'] }
}, async ({ steps }, ctx) => {
  for (let i = 0; i < steps; i++) {
    await sleep(2)
    ctx.progress(i + 1, steps)
  }
  return `done ${steps}`
})

server.resource('config://app', { mimeType: 'application/json' }, () => '{"debug": false}')
server.resource('users://{user_id}/profile', (uri, { user_id: id }) => `profile of ${id}`)

const transport = process.argv[2] || 'http'
const port = Number(process.argv[3] || 8000)
await server.listen({ transport, port })
