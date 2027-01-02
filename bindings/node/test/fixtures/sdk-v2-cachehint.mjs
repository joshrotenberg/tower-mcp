// SDK 2.x keeps `cacheHint` and `scopeChallenge` of a resource to itself: neither is listed.
import { McpServer, ResourceTemplate } from '@tower-mcp/server/v2'
import { serveStdio } from '@tower-mcp/server/v2/stdio'

serveStdio(() => {
  const server = new McpServer({ name: 'cachehint-v2', version: '1.0.0' })
  const hints = { cacheHint: { ttlMs: 0, cacheScope: 'private' }, scopeChallenge: () => undefined }
  server.registerResource('one', 'memo://one', { title: 'One', ...hints }, uri => ({ contents: [{ uri: uri.href, text: '1' }] }))
  server.registerResource('any', new ResourceTemplate('memo://any/{key}', { list: undefined }), { title: 'Any', ...hints },
    uri => ({ contents: [{ uri: uri.href, text: 'any' }] }))
  return server
})
