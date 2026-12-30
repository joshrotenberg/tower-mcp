// Raw JSON-RPC clients for the tests: no MCP library on the client side, so
// what is asserted is what is on the wire.
import { spawn } from 'node:child_process'
import { once } from 'node:events'
import { createInterface } from 'node:readline'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

export const root = dirname(dirname(fileURLToPath(import.meta.url)))

// Every server a test starts. A test that fails half way does not reach the
// line that stops its server; the server would then outlive the test file,
// keep its port, and (holding the file's pipes) keep the file from ending.
const started = new Set()
function track (child) {
  started.add(child)
  child.once('exit', () => started.delete(child))
  return child
}
process.on('exit', () => {
  for (const child of started) child.kill('SIGKILL')
})
export const example = name => join(root, 'examples', name)

export const INIT = {
  protocolVersion: '2025-06-18',
  capabilities: {},
  clientInfo: { name: 'raw-test-client', version: '1.0.0' }
}

/** Parse a streamable-HTTP response body: JSON, or SSE `data:` events. */
export function messages (contentType, body) {
  if (!contentType.includes('text/event-stream')) return body ? [JSON.parse(body)] : []
  return body.split(/\r?\n\r?\n/)
    .map(event => event.split(/\r?\n/).filter(l => l.startsWith('data:')).map(l => l.slice(5).trimStart()).join('\n'))
    .filter(Boolean)
    .map(data => JSON.parse(data))
}

export class HttpClient {
  constructor (url, headers = {}) {
    this.url = url
    this.headers = headers
    this.session = undefined
    this.id = 0
  }

  async post (message, { signal } = {}) {
    const headers = { 'content-type': 'application/json', accept: 'application/json, text/event-stream', ...this.headers }
    if (this.session) headers['mcp-session-id'] = this.session
    const response = await fetch(this.url, { method: 'POST', headers, body: JSON.stringify(message), signal })
    const session = response.headers.get('mcp-session-id')
    if (session) this.session = session
    return response
  }

  /** Send a request; returns every message of the response (notifications first, the result last). */
  async exchange (method, params) {
    const id = ++this.id
    const response = await this.post({ jsonrpc: '2.0', id, method, params })
    const all = messages(response.headers.get('content-type') || '', await response.text())
    return { id, status: response.status, all, reply: all.find(m => m.id === id) }
  }

  async request (method, params) {
    const { reply, status } = await this.exchange(method, params)
    if (!reply) throw new Error(`no reply to ${method} (HTTP ${status})`)
    return reply
  }

  async notify (method, params) {
    const response = await this.post({ jsonrpc: '2.0', method, params })
    await response.arrayBuffer()
    return response.status
  }

  async initialize () {
    const reply = await this.request('initialize', INIT)
    await this.notify('notifications/initialized')
    return reply
  }

  /**
   * Open the session's GET stream, where the engine sends notifications.
   * `seen` fills as events arrive; `until(predicate)` waits for one.
   */
  async listen () {
    const abort = new AbortController()
    const response = await fetch(this.url, {
      headers: { accept: 'text/event-stream', 'mcp-session-id': this.session },
      signal: abort.signal
    })
    if (response.status !== 200) throw new Error(`GET stream: HTTP ${response.status}`)
    return follow(response, abort)
  }
}

/** Spawn `node <script> ...args` and wait until its HTTP port accepts an initialize. */
export async function spawnHttp (script, port, extra = []) {
  const child = track(spawn(process.execPath, [script, 'http', String(port), ...extra], { stdio: ['ignore', 'inherit', 'inherit'] }))
  const url = `http://127.0.0.1:${port}/mcp`
  const deadline = Date.now() + 10_000
  for (;;) {
    if (child.exitCode !== null) throw new Error(`${script} exited with ${child.exitCode}`)
    try {
      const client = new HttpClient(url)
      await client.initialize()
      return { child, url, client, stop: () => stop(child) }
    } catch (e) {
      if (Date.now() > deadline) {
        child.kill('SIGKILL')
        throw new Error(`${script} did not come up on ${port}: ${e.message}`)
      }
      await new Promise(resolve => setTimeout(resolve, 20))
    }
  }
}

export async function stop (child) {
  if (child.exitCode !== null || child.signalCode !== null) return
  child.kill('SIGTERM')
  await once(child, 'exit')
}

/** A newline-delimited JSON-RPC client over a child's stdio. */
export class StdioClient {
  constructor (script, extra = []) {
    this.child = track(spawn(process.execPath, [script, 'stdio', ...extra], { stdio: ['pipe', 'pipe', 'inherit'] }))
    this.id = 0
    this.waiting = new Map()
    this.notifications = []
    this.lines = createInterface({ input: this.child.stdout })
    this.lines.on('line', line => {
      if (!line.trim()) return
      const message = JSON.parse(line)
      // A request of the server has its own ids: it is not the reply to ours of the same id.
      if (message.id !== undefined && message.method === undefined && this.waiting.has(message.id)) {
        this.waiting.get(message.id)(message)
        this.waiting.delete(message.id)
      } else {
        this.notifications.push(message)
      }
    })
  }

  send (message) {
    this.child.stdin.write(JSON.stringify(message) + '\n')
  }

  request (method, params, timeoutMs = 10_000) {
    const id = ++this.id
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error(`no reply to ${method} within ${timeoutMs} ms`)), timeoutMs)
      this.waiting.set(id, message => {
        clearTimeout(timer)
        resolve(message)
      })
      this.send({ jsonrpc: '2.0', id, method, params })
    })
  }

  notify (method, params) {
    this.send({ jsonrpc: '2.0', method, params })
  }

  async initialize () {
    const reply = await this.request('initialize', INIT)
    this.notify('notifications/initialized')
    return reply
  }

  /** Close stdin; the server must exit by itself. Resolves with the exit code. */
  async end (timeoutMs = 5000) {
    this.child.stdin.end()
    const timer = setTimeout(() => this.child.kill('SIGKILL'), timeoutMs)
    const [code, signal] = this.child.exitCode !== null ? [this.child.exitCode, null] : await once(this.child, 'exit')
    clearTimeout(timer)
    return signal || code
  }
}

/**
 * Read an SSE response as it arrives: the session's GET stream, or the answer
 * to a POST whose handler reports progress. `seen` fills as events arrive;
 * `until(predicate)` waits for one.
 */
export function follow (response, abort) {
  const seen = []
  // The events as they were written, for what parsing would hide (`5` or `5.0`).
  const raw = []
  const waiters = new Set()
  const pump = (async () => {
    const decoder = new TextDecoder()
    let buffer = ''
    try {
      for await (const chunk of response.body) {
        buffer += decoder.decode(chunk, { stream: true })
        let end
        while ((end = buffer.search(/\r?\n\r?\n/)) >= 0) {
          const event = buffer.slice(0, end)
          buffer = buffer.slice(end).replace(/^\r?\n\r?\n/, '')
          raw.push(event)
          seen.push(...messages('text/event-stream', event))
          for (const check of waiters) check()
        }
      }
    } catch (e) {
      if (e.name !== 'AbortError') throw e
    }
  })()
  return {
    seen,
    raw,
    until: (predicate, timeoutMs = 5000) => new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        waiters.delete(check)
        reject(new Error(`the stream did not deliver the expected event within ${timeoutMs} ms; saw ${JSON.stringify(seen)}`))
      }, timeoutMs)
      const check = () => {
        const found = seen.find(predicate)
        if (!found) return
        clearTimeout(timer)
        waiters.delete(check)
        resolve(found)
      }
      waiters.add(check)
      check()
    }),
    /** Resolves when the server has ended the stream. */
    done: pump,
    close: async () => {
      if (abort) abort.abort()
      await pump
    }
  }
}
