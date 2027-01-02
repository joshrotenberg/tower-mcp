// A server written the way the official SDK's docs write one. Only the import
// lines differ from the original:
//   import { McpServer, ResourceTemplate } from '@modelcontextprotocol/sdk/server/mcp.js'
//   import { StdioServerTransport } from '@modelcontextprotocol/sdk/server/stdio.js'
//   import { completable } from '@modelcontextprotocol/sdk/server/completable.js'
import { McpServer, ResourceTemplate, StdioServerTransport, completable, McpError, ErrorCode } from '@tower-mcp/server'
import { z } from 'zod'

const server = new McpServer({ name: 'sdk-style', version: '1.2.3' }, { instructions: 'Ported from the official SDK.' })

server.registerTool('add', {
  title: 'Addition Tool',
  description: 'Add two numbers',
  inputSchema: { a: z.number(), b: z.number().default(10).describe('defaults to ten') },
  outputSchema: { result: z.number() },
  annotations: { readOnlyHint: true }
}, async ({ a, b }) => {
  const output = { result: a + b }
  return { content: [{ type: 'text', text: JSON.stringify(output) }], structuredContent: output }
})

server.tool('greet', 'Greet someone', { name: z.string().min(2), shout: z.coerce.boolean().optional() }, async ({ name, shout }) => ({
  content: [{ type: 'text', text: shout ? `HELLO ${name.toUpperCase()}` : `Hello ${name}` }]
}))

server.tool('ping', async () => ({ content: [{ type: 'text', text: 'pong' }] }))

server.registerTool('no_args', { description: 'The callback gets only `extra`.' }, async (extra) => ({
  content: [{ type: 'text', text: `request ${extra.requestId} aborted=${extra.signal.aborted}` }]
}))

server.tool('explode', {}, async () => {
  throw new McpError(ErrorCode.InvalidParams, 'bad thing')
})

server.registerTool('notify', { inputSchema: { steps: z.number().int() } }, async ({ steps }, extra) => {
  for (let i = 1; i <= steps; i++) {
    await extra.sendNotification({
      method: 'notifications/progress',
      params: { progressToken: extra._meta?.progressToken, progress: i, total: steps }
    })
  }
  await extra.sendNotification({ method: 'notifications/message', params: { level: 'info', data: 'done', logger: 'notify' } })
  return { content: [{ type: 'text', text: 'ok' }] }
})

server.registerTool('ask', { inputSchema: { question: z.string() } }, async ({ question }, extra) => {
  const answer = await extra.sendRequest({
    method: 'elicitation/create',
    params: { message: question, requestedSchema: { type: 'object', properties: { reply: { type: 'string' } } } }
  })
  const roots = await extra.listRoots()
  return { content: [{ type: 'text', text: `${answer.action}:${answer.content?.reply}:${roots.roots.length}` }] }
})

server.registerTool('refuse', { inputSchema: { question: z.string() } }, async ({ question }, extra) => {
  try {
    await extra.elicit({ message: question, requestedSchema: { type: 'object', properties: {} } })
    return { content: [{ type: 'text', text: 'unexpected' }] }
  } catch (e) {
    return { content: [{ type: 'text', text: `${e.name}:${e.code}:${e.message}` }] }
  }
})

server.registerResource('readme', 'docs://readme', { title: 'Read me', mimeType: 'text/markdown' }, async (uri) => ({
  contents: [{ uri: uri.href, text: '# hello' }]
}))

server.resource('logo', 'img://logo', async () => new Uint8Array([1, 2, 3]))

server.registerResource('user', new ResourceTemplate('users://{userId}/profile', {
  list: undefined,
  complete: { userId: value => ['ada', 'alan', 'grace'].filter(n => n.startsWith(value)) }
}), { title: 'User profile' }, async (uri, { userId }) => {
  if (userId === 'nobody') throw new McpError(ErrorCode.InvalidParams, `no user ${userId}`, { userId })
  return { contents: [{ uri: uri.href, text: `user ${userId}` }] }
})

server.registerPrompt('review', {
  title: 'Code review',
  description: 'Review code',
  argsSchema: {
    code: z.string().describe('the code'),
    language: completable(z.string().optional(), value => ['rust', 'ruby', 'python'].filter(l => l.startsWith(value)))
  }
}, ({ code, language }) => ({
  messages: [{ role: 'user', content: { type: 'text', text: `Review this ${language ?? 'code'}:\n${code}` } }]
}))

server.prompt('hello', 'Say hello', () => ({ messages: [{ role: 'assistant', content: { type: 'text', text: 'hello' } }] }))

if (process.argv[2] === 'stdio') {
  await server.connect(new StdioServerTransport())
} else {
  const { port } = await server.listen({ port: Number(process.argv[3] || 0) })
  console.error(`listening on ${port}`)
}
