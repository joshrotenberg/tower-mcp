// A server written against the SDK's low-level `Server`, as four of the
// surveyed servers are, with only its imports changed.
import { Server } from '@tower-mcp/server/sdk/server/index.js'
import { StdioServerTransport } from '@tower-mcp/server/sdk/server/stdio.js'
import {
  CallToolRequestSchema, ListToolsRequestSchema, ListResourcesRequestSchema, ReadResourceRequestSchema,
  ListPromptsRequestSchema, GetPromptRequestSchema, ErrorCode, McpError
} from '@tower-mcp/server/sdk/types.js'

const server = new Server({ name: 'low', version: '2.0.0' }, { capabilities: { tools: {}, resources: {}, prompts: {}, logging: {} } })
const events = []
server.oninitialized = () => events.push('initialized')

const tools = [
  { name: 'write', description: 'Write.', inputSchema: { type: 'object', properties: { path: { type: 'string' } }, required: ['path'] }, annotations: { destructiveHint: true } },
  { name: 'about', title: 'About', inputSchema: { type: 'object', properties: {} }, _meta: { ui: { resourceUri: 'ui://x' } } },
  { name: 'ask', inputSchema: { type: 'object' } },
  { name: 'later', inputSchema: { type: 'object' } },
  { name: 'wait', inputSchema: { type: 'object' } }
]
server.setRequestHandler(ListToolsRequestSchema, async () => ({ tools }))
server.setRequestHandler(CallToolRequestSchema, async (request, extra) => {
  const { name, arguments: args } = request.params
  switch (name) {
    case 'write':
      if (typeof args?.path !== 'string') throw new McpError(ErrorCode.InvalidParams, 'path is required', { field: 'path' })
      return { content: [{ type: 'text', text: `wrote ${args.path}` }], structuredContent: { path: args.path }, _meta: { took: 1 } }
    case 'about':
      return {
        content: [{
          type: 'text',
          text: JSON.stringify({
            client: server.getClientVersion(),
            capabilities: Object.keys(server.getClientCapabilities() || {}).sort(),
            events,
            requestId: extra.requestId,
            meta: extra._meta
          })
        }]
      }
    case 'ask': {
      const roots = await server.listRoots()
      const answer = await server.elicitInput({ message: 'Sure?', requestedSchema: { type: 'object', properties: { ok: { type: 'boolean' } } } })
      return { content: [{ type: 'text', text: JSON.stringify({ roots: roots.roots, answer }) }] }
    }
    case 'later':
      // After the answer, outside any handler.
      setTimeout(() => {
        server.sendLoggingMessage({ level: 'info', data: 'afterwards' })
        server.sendToolListChanged()
      }, 30)
      return { content: [] }
    case 'wait':
      return new Promise((resolve, reject) => {
        extra.signal.addEventListener('abort', () => {
          server.sendLoggingMessage({ level: 'info', data: 'aborted' })
          reject(new Error('cancelled'))
        })
      })
    default:
      throw new Error(`Unknown tool: ${name}`)
  }
})
server.setRequestHandler(ListResourcesRequestSchema, async () => ({ resources: [{ uri: 'mem://b', name: 'b' }, { uri: 'mem://a', name: 'a', size: 3 }] }))
server.setRequestHandler(ReadResourceRequestSchema, async (request) => {
  const uri = request.params.uri
  if (uri === 'mem://a') return { contents: [{ uri, mimeType: 'text/plain', text: 'aaa' }] }
  throw new McpError(ErrorCode.InvalidRequest, `Unknown resource: ${uri}`)
})
server.setRequestHandler(ListPromptsRequestSchema, async () => ({ prompts: [{ name: 'p2', arguments: [{ name: 'x', required: true }] }, { name: 'p1' }] }))
server.setRequestHandler(GetPromptRequestSchema, async (request) => {
  if (request.params.name === 'p1') return { messages: [{ role: 'user', content: { type: 'text', text: 'one' } }] }
  throw new Error('no such prompt')
})

await server.connect(new StdioServerTransport())
