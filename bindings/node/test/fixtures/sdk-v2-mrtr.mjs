// SDK 2.x multi-round-trip tools: the handler returns `inputRequired(...)` and is
// called again with the answers. For a client before 2026-07-28 the server asks itself.
import { McpServer, acceptedContent, createRequestStateCodec, inputRequired, inputResponse } from '@tower-mcp/server/v2'
import { serveStdio } from '@tower-mcp/server/v2/stdio'
import { z } from 'zod'

const codec = createRequestStateCodec({ key: 'k'.repeat(32) })
const Confirm = z.object({ confirm: z.boolean().describe('Really?') })
serveStdio(() => {
  const server = new McpServer({ name: 'mrtr-v2', version: '1.0.0' }, { requestState: { verify: codec.verify } })
  server.server.oninitialized = () => { void server.server.listRoots().catch(() => {}) }
  server.registerTool('remove', { inputSchema: z.object({ what: z.string() }), outputSchema: z.object({ removed: z.string() }) }, async ({ what }, ctx) => {
    const state = ctx.mcpReq.requestState()
    const answer = inputResponse(ctx.mcpReq.inputResponses, 'ok')
    if (answer.kind !== 'elicit') {
      return inputRequired({
        inputRequests: { ok: inputRequired.elicit({ message: `Remove ${what}?`, requestedSchema: Confirm }) },
        requestState: await codec.mint({ what })
      })
    }
    const content = acceptedContent(ctx.mcpReq.inputResponses, 'ok', Confirm)
    if (!content || content.confirm !== true) throw new Error(`kept ${state.what}: ${answer.action}`)
    return { content: [{ type: 'text', text: `removed ${state.what}` }], structuredContent: { removed: state.what } }
  })
  server.registerTool('forever', {}, async () => inputRequired({ requestState: await codec.mint({}) }))
  return server
})
