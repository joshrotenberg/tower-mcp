// A server whose own code touches process.stdin and process.stdout: Node then
// switches both pipes to non-blocking, under the engine that reads and writes them.
import { McpServer } from '@tower-mcp/server/v2'
import { serveStdio } from '@tower-mcp/server/v2/stdio'

void process.stdin.isTTY
void process.stdout.isTTY
const server = new McpServer({ name: 'nonblocking', version: '1.0.0' })
server.registerTool('big', {}, async () => ({ content: [{ type: 'text', text: 'x'.repeat(1 << 20) }] }))
serveStdio(() => server)
