// Tools whose annotations have members the protocol does not name, as
// chrome-devtools-mcp lists them (`category`, `conditions`).
//   node annotations-extra.mjs stdio <sdk|native|native-plain>
import { Server } from '@tower-mcp/server'
import { McpServer } from '@tower-mcp/server/v2'
import { StdioServerTransport } from '@tower-mcp/server/v2/stdio'

const mode = process.argv[3] || 'sdk'
const done = () => ({ content: [{ type: 'text', text: 'done' }] })
if (mode === 'sdk') {
  const server = new McpServer({ name: 'extras', version: '1.0.0' })
  server.registerTool('click', { description: 'Click.', annotations: { category: 'input', readOnlyHint: false } }, done)
  server.registerTool('plain', { annotations: { readOnlyHint: true } }, done)
  server.registerTool('trace', { annotations: { category: 'performance', conditions: ['a', 'b'] }, _meta: { mine: true } }, done)
  // Larger than a pipe: the answer is written in pieces.
  server.registerTool('big', {}, () => ({ content: [{ type: 'text', text: 'x'.repeat(1 << 20) }] }))
  await server.connect(new StdioServerTransport())
} else {
  // The engine's plain stdio transport, or its two-way one.
  const server = new Server({ name: 'extras', version: '1.0.0', pageSize: 2, stdioClientRequests: mode !== 'native-plain' })
  server.tool('click', { annotations: { readOnlyHint: false }, annotationsExtra: { category: 'input' } }, () => 'done')
  server.tool('plain', { annotations: { readOnlyHint: true } }, () => 'done')
  server.tool('trace', { annotationsExtra: { category: 'performance', conditions: ['a', 'b'] }, _meta: { mine: true } }, () => 'done')
  await server.listen({ transport: 'stdio' })
}
