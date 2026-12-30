// SDK 2.x idioms of the reference servers: `serveStdio(factory, options)` with the
// handle used at once, and subscriptions kept by the server's own handlers.
import { McpServer } from '@tower-mcp/server/v2'
import { serveStdio } from '@tower-mcp/server/v2/stdio'

const subscribed = new Set()
const handle = serveStdio(({ era }) => {
  const server = new McpServer({ name: 'serve-v2', version: '1.0.0' })
  server.registerResource('doc', 'doc://one', {}, async (uri) => ({ contents: [{ uri: uri.href, text: era }] }))
  server.server.registerCapabilities({ resources: { subscribe: true } })
  server.server.setRequestHandler('resources/subscribe', async (request) => { subscribed.add(request.params.uri); return {} })
  server.server.setRequestHandler('resources/unsubscribe', async (request) => { subscribed.delete(request.params.uri); return {} })
  server.registerTool('touch', {}, async () => {
    // Any URI the server keeps, not only a registered resource.
    for (const uri of subscribed) await server.server.sendResourceUpdated({ uri })
    return { content: [{ type: 'text', text: `${typeof handle.close}:${subscribed.size}` }] }
  })
  return server
}, { onerror: (error) => { console.error(error); process.exitCode = 1 } })
