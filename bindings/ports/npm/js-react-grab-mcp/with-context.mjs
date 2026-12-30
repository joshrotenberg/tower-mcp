// Replay helper, used the same way for the original and the port: starts the server given on the
// command line, POSTs context.json to its local side channel (what a browser running React Grab
// does), and only then lets the MCP client's input through, so get_element_context has something
// to return at a known point of the session.
import { spawn } from 'node:child_process'
import { readFileSync } from 'node:fs'

const [contextFile, command, ...args] = process.argv.slice(2)
const base = `http://127.0.0.1:${process.env.PORT}`
const child = spawn(command, args, { stdio: ['pipe', 'inherit', 'inherit'] })
child.on('exit', code => process.exit(code ?? 1))
for (const signal of ['SIGTERM', 'SIGINT']) process.on(signal, () => child.kill(signal))

for (let attempt = 0; ; attempt++) {
  try {
    if ((await fetch(`${base}/health`)).ok) break
  } catch {}
  if (attempt > 400) throw new Error(`no context server on ${base}`)
  await new Promise(resolve => setTimeout(resolve, 25))
}
const posted = await fetch(`${base}/context`, { method: 'POST', body: readFileSync(contextFile) })
if (!posted.ok) throw new Error(`context was refused: ${posted.status}`)
process.stdin.pipe(child.stdin)
