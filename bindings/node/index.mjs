// ESM entry. The implementation is CommonJS, loaded with `require` rather
// than `import`: importing CommonJS makes Node start its WebAssembly export
// scanner, which costs about 10 MB of resident memory and a few milliseconds.
import { createRequire } from 'node:module'

const api = createRequire(import.meta.url)('./index.js')

export const {
  Server,
  McpServer,
  Context,
  ResourceTemplate,
  StdioServerTransport,
  McpError,
  ToolError,
  ErrorCode,
  InputRequired,
  elicitRequest,
  sampleRequest,
  rootsRequest,
  completable,
  engineVersion,
  version
} = api
export default api
