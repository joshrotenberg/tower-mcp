// Progress values of every kind, over stdio, where the engine writes them.
import { Server } from '@tower-mcp/server'

const server = new Server({ name: 'progress-numbers' })
server.tool('report', {}, async (args, ctx) => {
  ctx.progress(0.5, 1)
  ctx.progress(5, 10)
  ctx.progress(2.5)
  await new Promise(resolve => setTimeout(resolve, 20))
  return '"method":"notifications/progress","params":{"progress":5.0}'
})
await server.listen({ transport: 'stdio' })
