// Pack this package and this machine's binary package, install both tarballs
// into an empty directory, and run the echo example from there over HTTP and
// stdio. Proves that what `npm pack` produces is what a user can run.
// Nothing is published.
import { execFileSync, spawn } from 'node:child_process'
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const root = dirname(dirname(fileURLToPath(import.meta.url)))
const local = readdirSync(root).find(f => /^tower-mcp\..+\.node$/.test(f))
if (!local) throw new Error('no local build: run `npm run build` first')
const target = local.slice('tower-mcp.'.length, -'.node'.length)
if (!existsSync(join(root, 'npm', target, local))) throw new Error(`npm/${target}/${local} is missing: run \`npm run build\``)

const work = mkdtempSync(join(tmpdir(), 'tower-mcp-pack-'))
// npm is npm.cmd on Windows, which needs a shell to start.
const run = (cmd, args, cwd) => execFileSync(cmd, args, { cwd, encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'], shell: process.platform === 'win32' })
try {
  const tarballs = [root, join(root, 'npm', target)].map(dir =>
    join(work, run('npm', ['pack', '--silent', '--pack-destination', work], dir).trim().split('\n').pop()))
  const app = join(work, 'app')
  mkdirSync(app)
  writeFileSync(join(app, 'package.json'), '{"name":"app","private":true}\n')
  run('npm', ['install', '--no-audit', '--no-fund', '--silent', ...tarballs], app)
  copyFileSync(join(root, 'examples', 'echo.mjs'), join(app, 'echo.mjs'))

  // stdio: three lines in, two answers out, then the server exits on EOF.
  const lines = [
    { jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'pack-check', version: '1' } } },
    { jsonrpc: '2.0', method: 'notifications/initialized' },
    { jsonrpc: '2.0', id: 2, method: 'tools/call', params: { name: 'echo', arguments: { text: 'packed' } } }
  ].map(m => JSON.stringify(m)).join('\n') + '\n'
  const out = execFileSync(process.execPath, ['echo.mjs', 'stdio'], { cwd: app, input: lines, encoding: 'utf8', timeout: 10_000 })
  const answer = out.trim().split('\n').map(l => JSON.parse(l)).find(m => m.id === 2)
  if (answer?.result?.content?.[0]?.text !== 'packed') throw new Error(`stdio: unexpected output ${out}`)

  // HTTP.
  const port = 8199
  const child = spawn(process.execPath, ['echo.mjs', 'http', String(port)], { cwd: app, stdio: 'inherit' })
  try {
    const post = async (body, session) => {
      const headers = { 'content-type': 'application/json', accept: 'application/json, text/event-stream' }
      if (session) headers['mcp-session-id'] = session
      return fetch(`http://127.0.0.1:${port}/mcp`, { method: 'POST', headers, body: JSON.stringify(body) })
    }
    let init
    for (let i = 0; ; i++) {
      try {
        init = await post(JSON.parse(lines.split('\n')[0]))
        break
      } catch (e) {
        if (i > 200) throw e
        await new Promise(resolve => setTimeout(resolve, 25))
      }
    }
    const session = init.headers.get('mcp-session-id')
    await init.text()
    await (await post({ jsonrpc: '2.0', method: 'notifications/initialized' }, session)).text()
    const reply = await (await post({ jsonrpc: '2.0', id: 2, method: 'tools/call', params: { name: 'echo', arguments: { text: 'packed' } } }, session)).json()
    if (reply?.result?.content?.[0]?.text !== 'packed') throw new Error(`http: unexpected reply ${JSON.stringify(reply)}`)
  } finally {
    child.kill()
  }
  console.log(`ok: ${tarballs.map(t => t.split('/').pop()).join(' + ')} install into an empty directory and serve over stdio and HTTP`)
} finally {
  rmSync(work, { recursive: true, force: true })
}
