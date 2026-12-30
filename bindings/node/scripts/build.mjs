// Build the addon for this machine and put it next to index.js under the
// name the loader expects. CI builds the other targets the same way with
// `--target <triple>` (or with `napi build --platform --release`, which reads
// the `napi` block in package.json and produces the same file names).
import { execFileSync } from 'node:child_process'
import { copyFileSync, existsSync, renameSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const root = dirname(dirname(fileURLToPath(import.meta.url)))
const targets = {
  'linux-x64': ['linux-x64-gnu', 'libtower_mcp_node.so'],
  'linux-arm64': ['linux-arm64-gnu', 'libtower_mcp_node.so'],
  'darwin-x64': ['darwin-x64', 'libtower_mcp_node.dylib'],
  'darwin-arm64': ['darwin-arm64', 'libtower_mcp_node.dylib'],
  'win32-x64': ['win32-x64-msvc', 'tower_mcp_node.dll']
}
const key = `${process.platform}-${process.arch}`
if (!targets[key]) throw new Error(`no build target for ${key}`)
let [name, lib] = targets[key]
if (process.platform === 'linux' && !process.report.getReport().header.glibcVersionRuntime) name = name.replace('gnu', 'musl')

const debug = process.argv.includes('--debug')
execFileSync('cargo', ['build', '-p', 'tower-mcp-node', ...(debug ? [] : ['--release'])], { cwd: root, stdio: 'inherit' })
const built = join(root, '..', 'target', debug ? 'debug' : 'release', lib)
if (!existsSync(built)) throw new Error(`cargo did not produce ${built}`)
for (const to of [join(root, `tower-mcp.${name}.node`), join(root, 'npm', name, `tower-mcp.${name}.node`)]) {
  // Replaced, not overwritten: a server that is running has the old file
  // mapped, and writing into it takes that process down (SIGBUS or a crash
  // in whatever code is paged in next).
  copyFileSync(built, `${to}.new`)
  renameSync(`${to}.new`, to)
  console.log(`wrote ${to}`)
}
