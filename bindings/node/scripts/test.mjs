// `npm test`: the test files under `node --test`, with three limits so that a
// hang fails instead of holding the machine: every test and every file has a
// time limit, a file that is done exits even if something it started keeps
// its event loop alive, and whatever the run leaves behind (a fixture server
// of a test that failed half way) is killed with it, because the run has a
// process group of its own.
//
//   node scripts/test.mjs [test files...]   TOWER_MCP_TEST_TIMEOUT_MS=<per test, default 120000>
import { spawn } from 'node:child_process'
import { readdirSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const root = dirname(dirname(fileURLToPath(import.meta.url)))
const perTest = Number(process.env.TOWER_MCP_TEST_TIMEOUT_MS) || 120_000
const given = process.argv.slice(2)
const files = given.length
  ? given
  : readdirSync(join(root, 'test')).filter(name => name.endsWith('.test.mjs')).sort().map(name => join('test', name))
// A file is one test of the runner, so it gets the same limit as a test; the
// whole run gets that much for every file, which only a hang of the runner
// itself can reach.
const overall = perTest * (files.length + 1)

const group = process.platform !== 'win32'
const child = spawn(process.execPath, ['--test', `--test-timeout=${perTest}`, '--test-force-exit', ...files],
  { cwd: root, stdio: 'inherit', detached: group })

function sweep (signal) {
  try {
    // Negative: the whole group, which the fixtures of the tests are in.
    process.kill(group ? -child.pid : child.pid, signal)
  } catch {}
}

let timedOut = false
const deadline = setTimeout(() => {
  timedOut = true
  console.error(`test run exceeded ${overall} ms: killing it and everything it started`)
  sweep('SIGKILL')
}, overall)
for (const signal of ['SIGINT', 'SIGTERM', 'SIGHUP']) {
  process.on(signal, () => {
    sweep('SIGKILL')
    process.exit(1)
  })
}
child.on('exit', (code, signal) => {
  clearTimeout(deadline)
  // What a failed or timed-out test left running.
  sweep('SIGKILL')
  process.exit(timedOut || signal ? 1 : code ?? 1)
})
