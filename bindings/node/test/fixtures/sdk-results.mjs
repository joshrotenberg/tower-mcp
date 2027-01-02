// One server per SDK surface whose handlers return the results in
// sdk-results-shapes.mjs as they are. Run as
// `node sdk-results.mjs <stdio|http> [port] <surface>` with surface one of
// v1-legacy, v1-server, v1-mcp, v2-server, v2-mcp, v1-lists.
import { tool, read, prompt, list } from './sdk-results-shapes.mjs'

const http = process.argv[2] === 'http'
const surface = process.argv[http ? 4 : 3]
const v2 = surface.startsWith('v2')
const api = v2 ? await import('@tower-mcp/server/v2') : await import('@tower-mcp/server/sdk/types.js')
const transports = v2
  ? api
  : { ...await import('@tower-mcp/server/sdk/server/stdio.js'), ...await import('@tower-mcp/server/sdk/server/streamableHttp.js') }

let server
if (surface.endsWith('-mcp')) {
  const { McpServer } = v2 ? api : await import('@tower-mcp/server/sdk/server/mcp.js')
  server = new McpServer({ name: 'results', version: '1' })
  for (const name in tool) server.registerTool(name, { description: name }, async () => tool[name]())
  for (const name in read) server.registerResource(name, 'p://' + name, {}, async () => read[name]())
  for (const name in prompt) server.registerPrompt(name, { description: name }, async () => prompt[name]())
} else {
  const { Server } = v2 ? api : await import('@tower-mcp/server/sdk/server/index.js')
  // The list SDK 1.0.1 has built in: how a server written for it is ported.
  const legacy = surface === 'v1-legacy' ? { supportedProtocolVersions: ['2024-11-05', '2024-10-07'] } : {}
  const bad = surface === 'v1-lists'
  server = new Server({ name: 'results', version: '1' }, { capabilities: { tools: {}, resources: {}, prompts: {} }, ...legacy })
  const on = (schema, method, handler) => server.setRequestHandler(v2 ? method : api[schema], handler)
  on('ListToolsRequestSchema', 'tools/list', async () => bad ? list.tools() : { tools: Object.keys(tool).map(name => ({ name, inputSchema: { type: 'object' } })) })
  on('CallToolRequestSchema', 'tools/call', async request => tool[request.params.name]())
  on('ListResourcesRequestSchema', 'resources/list', async () => bad ? list.resources() : { resources: Object.keys(read).map(name => ({ uri: 'p://' + name, name })) })
  on('ListResourceTemplatesRequestSchema', 'resources/templates/list', async () => bad ? list.templates() : { resourceTemplates: [] })
  on('ReadResourceRequestSchema', 'resources/read', async request => read[request.params.uri.slice(4)]())
  on('ListPromptsRequestSchema', 'prompts/list', async () => bad ? list.prompts() : { prompts: Object.keys(prompt).map(name => ({ name })) })
  on('GetPromptRequestSchema', 'prompts/get', async request => prompt[request.params.name]())
}

const { StdioServerTransport, StreamableHTTPServerTransport, NodeStreamableHTTPServerTransport } = transports
await server.connect(http
  ? new (StreamableHTTPServerTransport || NodeStreamableHTTPServerTransport)({ port: Number(process.argv[3]), host: '127.0.0.1' })
  : new StdioServerTransport())
