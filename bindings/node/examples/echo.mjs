// The benchmark server: one tool, default settings.
//   node examples/echo.mjs [http|stdio] [port]
import { Server } from '@tower-mcp/server'

const server = new Server({ name: 'echo' })

server.tool('echo', {
  description: 'Echo the text back.',
  inputSchema: { type: 'object', properties: { text: { type: 'string' } }, required: ['text'] }
}, ({ text }) => text)

const transport = process.argv[2] || 'http'
const port = Number(process.argv[3] || 8000)
await server.listen({ transport, port })
