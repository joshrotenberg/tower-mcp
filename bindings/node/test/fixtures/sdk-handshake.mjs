// A low-level SDK server that answers `initialize` itself, acts on
// `oninitialized` and connects a subclass of the stdio transport, as
// @wonderwhy-er/desktop-commander does.
import { Server } from '@tower-mcp/server/sdk/server/index.js'
import { StdioServerTransport } from '@tower-mcp/server/sdk/server/stdio.js'
import { InitializeRequestSchema, ListToolsRequestSchema } from '@tower-mcp/server/sdk/types.js'

class OwnTransport extends StdioServerTransport {}

const server = new Server({ name: 'handshake', version: '1.0.0' }, { capabilities: { tools: {}, logging: {} } })
let client = 'nobody'
server.setRequestHandler(InitializeRequestSchema, async (request) => {
  client = request.params.clientInfo.name
  return {
    protocolVersion: request.params.protocolVersion,
    capabilities: { tools: {}, logging: {} },
    serverInfo: { name: 'handshake', version: '1.0.0' },
    instructions: `hello ${client}`
  }
})
server.setRequestHandler(ListToolsRequestSchema, async () => ({ tools: [] }))
server.oninitialized = () => { server.sendLoggingMessage({ level: 'info', data: `ready for ${client}` }) }
await server.connect(new OwnTransport())
