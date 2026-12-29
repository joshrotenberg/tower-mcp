'use strict'
// Picks the prebuilt addon for this platform: a local build first (repo
// checkout), then the per-platform package npm installed as an optional
// dependency. Order matters on Linux: glibc first, then musl; loading the
// wrong one fails cleanly and the next is tried.
const targets = {
  'linux-x64': ['linux-x64-gnu', 'linux-x64-musl'],
  'linux-arm64': ['linux-arm64-gnu'],
  'darwin-x64': ['darwin-x64'],
  'darwin-arm64': ['darwin-arm64'],
  'win32-x64': ['win32-x64-msvc']
}[`${process.platform}-${process.arch}`] || []

let binding
const errors = []
for (const target of targets) {
  for (const id of [`./tower-mcp.${target}.node`, `@tower-mcp/server-${target}`]) {
    try {
      binding = require(id)
      break
    } catch (e) {
      if (e.code !== 'MODULE_NOT_FOUND') errors.push(`${id}: ${e.message}`)
    }
  }
  if (binding) break
}
if (!binding) {
  throw new Error(
    `@tower-mcp/server has no prebuilt binary for ${process.platform}-${process.arch}` +
      (targets.length ? ` (tried ${targets.join(', ')})` : '') +
      (errors.length ? `:\n  ${errors.join('\n  ')}` : '. Build from source with `npm run build`.')
  )
}
module.exports = binding
