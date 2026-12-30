// One tool that tells in which order its calls started, on each surface a
// server can be written against. The surface is the argument after `stdio`.
import { Server as Native, McpServer } from '@tower-mcp/server'
import { Server as LowLevel } from '@tower-mcp/server/sdk/server/index.js'
import { StdioServerTransport } from '@tower-mcp/server/sdk/server/stdio.js'
import { CallToolRequestSchema, ListToolsRequestSchema } from '@tower-mcp/server/sdk/types.js'
import { McpServer as McpServerV2 } from '@tower-mcp/server/v2'
import { serveStdio } from '@tower-mcp/server/v2/stdio'
import { z } from 'zod'

const started = []
// Long enough that every call of a batch has started before the first ends.
async function mark (n) {
  started.push(n)
  await new Promise(resolve => setTimeout(resolve, 20))
  return { content: [{ type: 'text', text: JSON.stringify(started) }] }
}

const surface = process.argv[3]
const info = { name: 'order', version: '1.0.0' }
if (surface === 'native') {
  const server = new Native(info)
  server.tool('mark', { inputSchema: { type: 'object', properties: { n: { type: 'number' } } } }, ({ n }) => mark(n))
  await server.listen({ transport: 'stdio' })
} else if (surface === 'mcp') {
  const server = new McpServer(info)
  server.registerTool('mark', { inputSchema: { n: z.number() } }, ({ n }) => mark(n))
  await server.connect(new StdioServerTransport())
} else if (surface === 'low') {
  const server = new LowLevel(info, { capabilities: { tools: {} } })
  server.setRequestHandler(ListToolsRequestSchema, async () => ({ tools: [{ name: 'mark', inputSchema: { type: 'object' } }] }))
  server.setRequestHandler(CallToolRequestSchema, request => mark(request.params.arguments.n))
  await server.connect(new StdioServerTransport())
} else if (surface === 'v2') {
  const server = new McpServerV2(info)
  server.registerTool('mark', { inputSchema: z.object({ n: z.number() }) }, ({ n }) => mark(n))
  serveStdio(() => server)
} else {
  throw new Error(`unknown surface ${surface}`)
}
