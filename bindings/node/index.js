'use strict'
// @tower-mcp/server: the Rust engine owns the socket, the protocol, JSON,
// sessions, streaming and auth. This file only keeps the handler tables,
// turns them into one spec for the engine, and answers `dispatch`.
//
// Nothing is imported here besides the addon: start-up time and idle memory
// are part of the contract. zod support lives in ./zod.js and loads on first
// use.

const native = require('./native.js')

// Result tags and message kinds shared with src/lib.rs.
const TEXT = 0
const RAW = 1
const INPUT_REQUIRED = 2
const RAISED = 3
const RPC = 4
const TOOL = 0
const RESOURCE = 1
const TEMPLATE = 2
const PROMPT = 3
const COMPLETION = 4
const MSG_CANCEL = 5
const MSG_OP_OK = 6
const MSG_OP_ERR = 7
const MSG_EXIT = 8
const MSG_STOPPED = 9

const ErrorCode = Object.freeze({
  ConnectionClosed: -32000,
  RequestTimeout: -32001,
  UrlElicitationRequired: -32042,
  ParseError: -32700,
  InvalidRequest: -32600,
  MethodNotFound: -32601,
  InvalidParams: -32602,
  InternalError: -32603
})

/** A JSON-RPC error with an explicit code. Same shape as the official SDK's. */
class McpError extends Error {
  constructor (code, message, data) {
    super(`MCP error ${code}: ${message}`)
    this.name = 'McpError'
    this.code = code
    this.data = data
  }
}

/** Throw from a tool to return a result with `isError: true` and this text. */
class ToolError extends Error {
  constructor (message) {
    super(message)
    this.name = 'ToolError'
  }
}

/** Return from an `mrtr` tool to ask the client for more input (2026-07-28). */
class InputRequired {
  constructor (value) {
    this.value = value
  }
}

/** An `elicitation/create` request for `InputRequired`: a message and the JSON Schema of the form. */
function elicitRequest (message, requestedSchema = { type: 'object', properties: {} }, extra) {
  if (message !== null && typeof message === 'object') return { method: 'elicitation/create', params: message }
  return { method: 'elicitation/create', params: { mode: 'form', message, requestedSchema, ...extra } }
}

/** A `sampling/createMessage` request for `InputRequired`: text, messages, or the whole params object. */
function sampleRequest (messages, extra) {
  let params
  if (isPlain(messages) && Array.isArray(messages.messages)) params = messages
  else {
    params = {
      messages: (Array.isArray(messages) ? messages : [messages]).map(m =>
        typeof m === 'string' ? { role: 'user', content: { type: 'text', text: m } } : m),
      maxTokens: 1024,
      ...extra
    }
  }
  return { method: 'sampling/createMessage', params }
}

/** A `roots/list` request for `InputRequired`. */
function rootsRequest () {
  return { method: 'roots/list', params: {} }
}

/** A URI template for `resource()` / `registerResource()`, as in the official SDK. */
class ResourceTemplate {
  constructor (uriTemplate, callbacks = {}) {
    this._template = String(uriTemplate)
    this._callbacks = callbacks || {}
  }

  get uriTemplate () {
    return this._template
  }

  get listCallback () {
    return this._callbacks.list
  }

  completeCallback (variable) {
    return this._callbacks.complete ? this._callbacks.complete[variable] : undefined
  }
}

/** Accepted by `server.connect()` so a stdio server ports without edits. */
class StdioServerTransport {}

const COMPLETABLE = Symbol.for('mcp.completable')

/** Attach a completion callback to a zod prompt argument, as in the official SDK. */
function completable (schema, complete) {
  Object.defineProperty(schema, COMPLETABLE, { value: { complete }, enumerable: false })
  return schema
}

function isZod (x) {
  return x !== null && typeof x === 'object' &&
    (typeof x._zod === 'object' || (typeof x._def === 'object' && typeof x.parse === 'function'))
}

function isPlain (x) {
  if (x === null || typeof x !== 'object') return false
  const proto = Object.getPrototypeOf(x)
  return proto === Object.prototype || proto === null
}

function isZodShape (x) {
  if (!isPlain(x) || isZod(x)) return false
  const values = Object.values(x)
  return values.length > 0 && values.every(isZod)
}

function rpcError (failure) {
  if (typeof failure.code !== 'number') return new Error(failure.message)
  const error = new McpError(failure.code, failure.message, failure.data == null ? undefined : failure.data)
  return error
}

const BLOCKS = new Set(['text', 'image', 'audio', 'resource', 'resource_link'])

function block (item) {
  if (typeof item === 'string') return { type: 'text', text: item }
  if (item !== null && typeof item === 'object' && BLOCKS.has(item.type)) return item
  return null
}

/** A CallToolResult for anything a tool returned that is not a string. */
function toolResult (value) {
  if (value == null) return { content: [] }
  if (typeof value === 'object') {
    if (Array.isArray(value.content)) return value
    if ('structuredContent' in value || 'isError' in value) return { content: [], ...value }
    const one = block(value)
    if (one) return { content: [one] }
    if (Array.isArray(value) && value.length) {
      const blocks = value.map(block)
      if (blocks.every(Boolean)) return { content: blocks }
    }
  }
  const text = JSON.stringify(value)
  const result = { content: [{ type: 'text', text: text === undefined ? String(value) : text }] }
  if (isPlain(value)) result.structuredContent = value
  return result
}

function resourceResult (value, uri, mimeType) {
  if (value !== null && typeof value === 'object' && Array.isArray(value.contents)) return value
  const entry = { uri }
  if (value instanceof Uint8Array) {
    entry.mimeType = mimeType || 'application/octet-stream'
    entry.blob = Buffer.from(value.buffer, value.byteOffset, value.byteLength).toString('base64')
  } else {
    entry.mimeType = mimeType || 'application/json'
    entry.text = JSON.stringify(value === undefined ? null : value)
  }
  return { contents: [entry] }
}

function promptMessage (item) {
  if (item !== null && typeof item === 'object' && typeof item.role === 'string') {
    const content = block(item.content)
    return content ? { role: item.role, content } : item
  }
  const content = block(item)
  if (!content) throw new TypeError('a prompt handler must return text, messages or { messages }')
  return { role: 'user', content }
}

function promptResult (value, description) {
  if (value !== null && typeof value === 'object' && Array.isArray(value.messages)) return value
  const result = { messages: (Array.isArray(value) ? value : [value]).map(promptMessage) }
  if (description) result.description = description
  return result
}

const noop = () => {}

/**
 * The addon's functions for one running server. The addon keeps the server in
 * a table and gives out its number; nothing native is held by a JavaScript
 * object. A listening server is not garbage: the engine holds its `dispatch`
 * function, so it runs until `close()` or the end of the process, and
 * `close()` is what removes it from the table.
 */
function bind (handle) {
  return {
    port: native.port(handle),
    resolve: (id, tag, payload) => native.resolve(handle, id, tag, payload),
    progress: (id, progress, total, message) => native.progress(handle, id, progress, total, message),
    op: (id, name, args) => native.op(handle, id, name, args),
    opAsync: (id, op, name, args) => native.opAsync(handle, id, op, name, args),
    watch: id => native.watch(handle, id),
    dynamic: (op, args) => native.dynamic(handle, op, args),
    notify: (op, args) => native.notify(handle, op, args),
    stop: () => native.stop(handle)
  }
}

/**
 * The request context: the second argument of every handler. It also answers
 * to the names the official SDK's `extra` uses (`signal`, `requestId`,
 * `_meta`, `sendNotification`, `sendRequest`).
 */
class Context {
  constructor (server, id) {
    this._s = server
    this._id = id
    this._ac = undefined
  }

  _op (name, args) {
    const n = this._s._n
    if (!n) return null
    const out = n.op(this._id, name, args === undefined ? undefined : JSON.stringify(args))
    if (out == null) return null
    if (out.charCodeAt(0) === 33) throw rpcError(JSON.parse(out.slice(1)))
    return JSON.parse(out)
  }

  _wait (name, args) {
    const s = this._s
    return new Promise((resolve, reject) => {
      if (!s._n) return reject(new Error('the server is closed'))
      const op = s._nextOp = (s._nextOp + 1) >>> 0
      s._ops.set(op, [resolve, reject])
      try {
        s._n.opAsync(this._id, op, name, JSON.stringify(args === undefined ? null : args))
      } catch (e) {
        s._ops.delete(op)
        reject(e)
      }
    })
  }

  // -- never wait -----------------------------------------------------------
  get requestId () { return this._op('request_id') }
  get clientInfo () { return this._op('client_info') }
  get requestMeta () { return this._op('request_meta') }
  get _meta () { return this._op('request_meta') || undefined }
  get progressToken () { return this._op('progress_token') }
  get inputResponses () { return this._op('input_responses') }
  get requestState () { return this._op('request_state') }
  get canSample () { return this._op('can_sample') === true }
  get canElicit () { return this._op('can_elicit') === true }
  /** The 2026-07-28 per-request `_meta` (protocol version, client info, capabilities), or null on an older session. */
  get perRequestMeta () { return this._op('per_request_meta') }
  get clientCapabilities () { return this._op('client_capabilities') }
  /** Who the engine authenticated (`http.auth`), or null. */
  get auth () { return this._op('auth') }
  /** The same in the official SDK's `AuthInfo` shape, or undefined. */
  get authInfo () {
    const auth = this._op('auth')
    if (!auth) return undefined
    return { token: '', clientId: auth.client_id || auth.subject || '', scopes: auth.scopes || [], extra: auth }
  }
  /** A stable identifier for this request's session; undefined when the transport has none. */
  get sessionId () { return this._op('session_key') || undefined }

  isCancelled () { return this._op('is_cancelled') === true }

  /** Aborts when the client cancels the request or goes away. */
  get signal () {
    if (!this._ac) {
      this._ac = new AbortController()
      const s = this._s
      if (this.isCancelled()) this._ac.abort()
      // `watch` is false once the call has been answered: nothing to track.
      else if (s._n && s._n.watch(this._id)) s._signals.set(this._id, this._ac)
    }
    return this._ac.signal
  }

  encodeState (state) { return this._op('encode_state', state === undefined ? null : state) }
  decodeState (token) { return this._op('decode_state', token === undefined ? null : token) }

  /**
   * Ask the client for more input and have it call again (2026-07-28).
   * `requests` maps a key to `elicitRequest()`, `sampleRequest()` or
   * `rootsRequest()`. `state` is any JSON value: it is signed with the
   * server's `requestStateKey` and comes back from `decodeState()`.
   */
  inputRequired (requests, state) {
    const value = {}
    if (requests && Object.keys(requests).length) value.inputRequests = requests
    if (state !== undefined) value.requestState = this.encodeState(state)
    return new InputRequired(value)
  }

  /** Send `notifications/progress` if the client asked for progress. */
  progress (progress, total, message) {
    const n = this._s._n
    if (n) n.progress(this._id, Number(progress), total == null ? undefined : Number(total), message == null ? undefined : String(message))
  }

  log (level, data, logger) { this._op('log', { level, data, logger }) }
  debug (data, logger) { this.log('debug', data, logger) }
  info (data, logger) { this.log('info', data, logger) }
  warning (data, logger) { this.log('warning', data, logger) }
  error (data, logger) { this.log('error', data, logger) }

  notifyResourceUpdated (uri) { return this._op('notify_resource_updated', String(uri)) }
  notifyToolsListChanged () { return this._op('notify_tools_list_changed') }
  notifyPromptsListChanged () { return this._op('notify_prompts_list_changed') }
  notifyResourcesListChanged () { return this._op('notify_resources_list_changed') }

  // -- wait for the client --------------------------------------------------
  /** `sampling/createMessage`. `params` is the request params object. */
  sample (params) { return this._wait('sample', params) }
  /** `elicitation/create`. `params` is the request params object. */
  elicit (params) { return this._wait('elicit', params) }
  listRoots () { return this._wait('list_roots', {}) }
  /** Any server-to-client request. */
  // `params: null` sends the request without params (over stdio; HTTP writes the null).
  request (method, params) { return this._wait('request', { method, params: params === null ? null : params || {} }) }

  // -- the official SDK's `extra` -------------------------------------------
  sendRequest (request) { return this.request(request.method, request.params) }

  async sendNotification (notification) {
    const params = notification.params || {}
    switch (notification.method) {
      case 'notifications/progress':
        return this.progress(params.progress, params.total, params.message)
      case 'notifications/message':
        return this.log(params.level, params.data, params.logger)
      case 'notifications/resources/updated':
        return void this.notifyResourceUpdated(params.uri)
      case 'notifications/tools/list_changed':
        return void this.notifyToolsListChanged()
      case 'notifications/prompts/list_changed':
        return void this.notifyPromptsListChanged()
      case 'notifications/resources/list_changed':
        return void this.notifyResourcesListChanged()
      default:
        throw new Error(`sendNotification: ${notification.method} is not supported`)
    }
  }
}

const TOOL_KEYS = ['description', 'inputSchema', 'outputSchema', 'annotations', '_meta', 'meta', 'mrtr',
  'skipInputValidation', 'skipOutputValidation', 'taskSupport']
const LABELS = ['Tool', 'Resource', 'Resource template', 'Prompt']
const ADD = ['add_tool', 'add_resource', 'add_template', 'add_prompt']
const REMOVE = ['remove_tool', 'remove_resource', 'remove_template', 'remove_prompt']

function defined (object) {
  const out = {}
  for (const key in object) if (object[key] !== undefined) out[key] = object[key]
  return out
}

function meta (config) {
  return config._meta !== undefined ? config._meta : config.meta
}

let zod
function compile (schema, what, io) {
  zod = zod || require('./zod.js')
  return zod.compile(schema, what, io)
}

/** An MCP server. Register handlers, then `listen()`. */
class Server {
  /**
   * `info` is `{ name, version, title, instructions, ... }`; any other key is
   * an engine option (`pageSize`, `dynamic`, `requestStateKey`, ...). The
   * official SDK's second argument (`{ instructions, capabilities }`) is
   * accepted too; capabilities follow from what is registered.
   */
  constructor (info = {}, options = {}) {
    if (typeof info === 'string') info = { name: info }
    const { name, version, ...rest } = { ...info, ...options }
    delete rest.capabilities
    this.name = name || 'tower-mcp'
    this.version = version || '0.0.0'
    this._options = rest
    // Tools, resources, templates, prompts: indexed by kind.
    this._lists = [[], [], [], []]
    this._completion = undefined
    // Any throw from a tool is an `isError` result, as in the official SDK.
    this._sdkErrors = false
    this._n = undefined
    this._handle = undefined
    this._ops = new Map()
    this._nextOp = 0
    this._signals = new Map()
    this._tables = undefined
    /** The official SDK keeps its low-level server here; code that reaches through it lands on this object. */
    this.server = this
  }

  // -- registration ---------------------------------------------------------
  _register (kind, entry) {
    const list = this._lists[kind]
    const label = LABELS[kind]
    if (list.some(e => e.key === entry.key)) throw new Error(`${label} ${entry.key} is already registered`)
    entry.kind = kind
    entry.enabled = true
    entry.wire = undefined
    list.push(entry)
    if (this._n) this._install(entry)
    const handle = {
      get enabled () { return entry.enabled },
      enable: () => handle.update({ enabled: true }),
      disable: () => handle.update({ enabled: false }),
      remove: () => handle.update({ name: null }),
      update: (updates) => {
        if (this._n && entry.wire !== undefined) this._uninstall(entry)
        if (updates.enabled !== undefined) entry.enabled = updates.enabled
        if (updates.callback !== undefined) entry.fn = updates.callback
        if (updates.paramsSchema !== undefined) entry.config.inputSchema = updates.paramsSchema
        if (updates.template !== undefined) entry.template = updates.template
        if (updates.uri !== undefined && kind === RESOURCE) entry.key = entry.uri = updates.uri
        if (updates.metadata !== undefined) Object.assign(entry.config, updates.metadata)
        for (const key of ['title', 'description', 'outputSchema', 'annotations', '_meta', 'argsSchema']) {
          if (updates[key] !== undefined) entry.config[key] = updates[key]
        }
        if (updates.name === null) {
          const at = list.indexOf(entry)
          if (at >= 0) list.splice(at, 1)
          return
        }
        if (typeof updates.name === 'string') {
          entry.name = updates.name
          if (kind !== RESOURCE) entry.key = updates.name
        }
        if (this._n && entry.enabled) this._install(entry)
      }
    }
    return handle
  }

  /** Add an entry to a server that is already listening (needs `dynamic: true`). */
  _install (entry) {
    const table = this._tables[entry.kind]
    const { spec, slot } = this._compile(entry, table.length)
    table.push(slot)
    try {
      this._n.dynamic(ADD[entry.kind], JSON.stringify(spec))
    } catch (e) {
      table.pop()
      throw e
    }
    entry.wire = spec.uriTemplate || spec.uri || spec.name
  }

  _uninstall (entry) {
    this._n.dynamic(REMOVE[entry.kind], JSON.stringify(entry.wire))
    entry.wire = undefined
  }

  _tool (name, config, fn, sdk) {
    if (typeof fn !== 'function') throw new TypeError(`tool ${name}: the handler must be a function`)
    return this._register(TOOL, { key: name, name, config: { ...config }, fn, sdk })
  }

  /**
   * `tool(name, { description, inputSchema, ... }, handler)`: handler is
   * `(args, ctx)`. The official SDK's positional forms also work:
   * `tool(name, [description], [zodShape], [annotations], cb)`.
   */
  tool (name, ...rest) {
    if (rest.length === 2 && isPlain(rest[0]) && !isZodShape(rest[0]) && TOOL_KEYS.some(k => k in rest[0])) {
      return this._tool(name, rest[0], rest[1], false)
    }
    const config = {}
    if (typeof rest[0] === 'string') config.description = rest.shift()
    if (rest.length > 1) {
      const first = rest[0]
      if (isZod(first) || isZodShape(first) || (isPlain(first) && Object.keys(first).length === 0)) {
        config.inputSchema = rest.shift()
        if (rest.length > 1 && rest[0] !== null && typeof rest[0] === 'object') config.annotations = rest.shift()
      } else if (first !== null && typeof first === 'object') {
        if (Object.values(first).some(v => v !== null && typeof v === 'object')) {
          throw new Error(`Tool ${name} expected a Zod schema or ToolAnnotations, but received an unrecognized object`)
        }
        config.annotations = rest.shift()
      }
    }
    return this._tool(name, config, rest[0], true)
  }

  /** The official SDK's `registerTool(name, config, cb)`. Without `inputSchema`, `cb` is `(ctx)`. */
  registerTool (name, config, cb) {
    return this._tool(name, config || {}, cb, true)
  }

  _resource (target, name, config, fn) {
    if (typeof fn !== 'function') throw new TypeError(`resource ${name}: the handler must be a function`)
    config = { ...config }
    if (target instanceof ResourceTemplate || (typeof target === 'string' && target.includes('{'))) {
      const template = target instanceof ResourceTemplate ? target : new ResourceTemplate(target)
      return this._register(TEMPLATE, { key: name, name, template, config, fn })
    }
    return this._register(RESOURCE, { key: String(target), name, uri: String(target), config, fn })
  }

  /**
   * `resource(uri, [config], handler)`, where a URI with `{placeholders}` is
   * a template; or the official SDK's `resource(name, uriOrTemplate, [metadata], cb)`.
   * Handlers are `(uri: URL, ctx)` and, for templates, `(uri: URL, variables, ctx)`.
   */
  resource (first, ...rest) {
    if (typeof rest[0] === 'string' || rest[0] instanceof ResourceTemplate) {
      const target = rest.shift()
      const config = rest.length > 1 ? rest.shift() : {}
      return this._resource(target, first, config, rest[0])
    }
    const config = rest.length > 1 ? rest.shift() : {}
    return this._resource(first, (config && config.name) || first, config, rest[0])
  }

  /** The official SDK's `registerResource(name, uriOrTemplate, config, cb)`. */
  registerResource (name, target, config, cb) {
    return this._resource(target, name, config || {}, cb)
  }

  _prompt (name, config, fn, sdk) {
    if (typeof fn !== 'function') throw new TypeError(`prompt ${name}: the handler must be a function`)
    return this._register(PROMPT, { key: name, name, config: { ...config }, fn, sdk })
  }

  /**
   * `prompt(name, { description, arguments | argsSchema }, handler)` or the
   * official SDK's `prompt(name, [description], [zodShape], cb)`.
   */
  prompt (name, ...rest) {
    if (rest.length === 2 && isPlain(rest[0]) && !isZodShape(rest[0]) && Object.keys(rest[0]).length) {
      return this._prompt(name, rest[0], rest[1], false)
    }
    const config = {}
    if (typeof rest[0] === 'string') config.description = rest.shift()
    if (rest.length > 1) config.argsSchema = rest.shift()
    return this._prompt(name, config, rest[0], true)
  }

  /** The official SDK's `registerPrompt(name, config, cb)`. Without `argsSchema`, `cb` is `(ctx)`. */
  registerPrompt (name, config, cb) {
    return this._prompt(name, config || {}, cb, true)
  }

  /** Register the `completion/complete` handler: `fn(params, ctx) -> string[] | { completion }`. */
  completion (fn) {
    if (this._n) throw new Error('register the completion handler before listen()')
    this._completion = fn
    return this
  }

  /**
   * Serve an Agent Skill (`skill://<path>/SKILL.md` and its files). `files`
   * maps a path inside the skill to text or bytes. `{ listed: false }` keeps
   * it readable but out of `skills/list`.
   */
  skill (path, skillMd, files = {}, options = {}) {
    if (this._n) throw new Error('register skills before listen()')
    const entries = {}
    for (const name in files) {
      const content = files[name]
      entries[name] = content instanceof Uint8Array
        ? { base64: Buffer.from(content.buffer, content.byteOffset, content.byteLength).toString('base64') }
        : content
    }
    const skills = this._options.skills = this._options.skills || []
    skills.push({ path, skillMd, files: entries, unlisted: options.listed === false })
    return this
  }

  /** Serve every skill found under a directory. */
  skillsDir (path) {
    if (this._n) throw new Error('register skills before listen()')
    const dirs = this._options.skillDirs = this._options.skillDirs || []
    dirs.push(String(path))
    return this
  }

  // -- the spec and the handler tables --------------------------------------
  /** One registration as the engine's spec entry plus the slot `dispatch` calls. */
  _compile (entry, handler) {
    const server = this
    const ctx = id => new Context(server, id)
    // Read `fn` through the entry so `update({ callback })` before listen() takes effect.
    const { config, name, fn } = entry
    switch (entry.kind) {
      case TOOL: {
        const { inputSchema: input = config.paramsSchema, outputSchema: output, paramsSchema, _meta, meta: _, ...rest } = config
        let inputSchema, run
        let skipInputValidation = config.skipInputValidation
        if (input !== undefined && (isZod(input) || isZodShape(input) || (isPlain(input) && !Object.keys(input).length))) {
          // zod is the validator, as in the official SDK; the engine's own
          // JSON Schema check would only reject the same input twice.
          const compiled = compile(input, `tool ${name}`, 'input')
          inputSchema = compiled.json
          if (skipInputValidation === undefined) skipInputValidation = true
          run = (args, id) => compiled.parse(args).then(
            parsed => fn(parsed, ctx(id)),
            error => {
              throw new McpError(ErrorCode.InvalidParams,
                `Input validation error: Invalid arguments for tool ${name}: ${error.message}`)
            })
        } else if (input !== undefined) {
          inputSchema = input
          run = (args, id) => fn(args, ctx(id))
        } else {
          run = entry.sdk ? (args, id) => fn(ctx(id)) : (args, id) => fn(args, ctx(id))
        }
        let outputSchema = output
        if (output !== undefined && (isZod(output) || isZodShape(output))) {
          outputSchema = compile(output, `tool ${name} output`, 'output').json
        }
        return {
          // A coded error thrown by the handler is the JSON-RPC error of the call.
          spec: defined({ rpcErrors: true, ...rest, name, handler, inputSchema, outputSchema, meta: meta(config), skipInputValidation }),
          slot: { run, tool: true }
        }
      }
      case RESOURCE:
        return {
          spec: defined({ ...config, _meta: undefined, uri: entry.uri, name, handler, meta: meta(config) }),
          slot: {
            run: (args, id) => fn(new URL(args.uri), ctx(id)),
            out: (value, args) => resourceResult(value, args.uri, config.mimeType)
          }
        }
      case TEMPLATE:
        return {
          spec: defined({ ...config, _meta: undefined, uriTemplate: entry.template.uriTemplate, name, handler, meta: meta(config) }),
          slot: {
            run: (args, id) => fn(new URL(args.uri), args.params, ctx(id)),
            out: (value, args) => resourceResult(value, args.uri, config.mimeType)
          }
        }
      default: {
        let args = config.arguments
        let run
        if (config.argsSchema !== undefined) {
          const compiled = compile(config.argsSchema, `prompt ${name}`, 'input')
          args = compiled.arguments()
          entry.shape = compiled.shape
          run = (values, id) => compiled.parse(values).then(
            parsed => fn(parsed, ctx(id)),
            error => {
              throw new McpError(ErrorCode.InvalidParams, `Invalid arguments for prompt ${name}: ${error.message}`)
            })
        } else {
          run = entry.sdk ? (values, id) => fn(ctx(id)) : (values, id) => fn(values, ctx(id))
        }
        return {
          spec: defined({ name, handler, title: config.title, description: config.description, arguments: args, meta: meta(config) }),
          slot: { run, out: value => promptResult(value, config.description) }
        }
      }
    }
  }

  _build (http) {
    // `jsNumbers`: progress of 5 is written `5` on every path, as JSON.stringify writes it.
    const spec = { name: this.name, version: this.version, toolRpcErrors: true, jsNumbers: true, ...this._options, http }
    const tables = [[], [], [], [], []]
    const keys = ['tools', 'resources', 'templates', 'prompts']
    for (let kind = 0; kind < 4; kind++) {
      spec[keys[kind]] = this._lists[kind].filter(e => e.enabled).map((entry, handler) => {
        const compiled = this._compile(entry, handler)
        tables[kind].push(compiled.slot)
        entry.wire = compiled.spec.uriTemplate || compiled.spec.uri || compiled.spec.name
        return compiled.spec
      })
    }
    if (spec.registrationOrder) {
      // By key, so an entry keeps its place when it is disabled and enabled
      // again. One first registered after listen() comes after these.
      const keysOf = kind => this._lists[kind].map(e => e.kind === TEMPLATE ? e.template.uriTemplate : e.key)
      spec.listOrder = { tools: keysOf(TOOL), resources: keysOf(RESOURCE), templates: keysOf(TEMPLATE), prompts: keysOf(PROMPT) }
    }
    if (spec.dynamic && this._sdkErrors && spec.dynamicKinds === undefined) {
      // The official SDK advertises a capability once something of that kind
      // is registered; an attached registry advertises it even when empty.
      spec.dynamicKinds = []
      if (this._lists[TOOL].length) spec.dynamicKinds.push('tools')
      if (this._lists[RESOURCE].length || this._lists[TEMPLATE].length) spec.dynamicKinds.push('resources')
      if (this._lists[PROMPT].length) spec.dynamicKinds.push('prompts')
    }
    const complete = this._completion || this._completer()
    if (complete) {
      spec.completionHandler = 0
      tables[COMPLETION].push({
        raw: true,
        run: (params, id) => complete(params, new Context(this, id)),
        out: value => {
          if (Array.isArray(value)) value = { completion: { values: value } }
          const completion = value.completion
          if (completion.values.length > 100) {
            value = { ...value, completion: { total: completion.values.length, hasMore: true, ...completion, values: completion.values.slice(0, 100) } }
          }
          return value
        }
      })
    }
    return { spec, tables }
  }

  /** Completion from `completable()` prompt arguments and `ResourceTemplate` callbacks. */
  _completer () {
    const templates = () => this._lists[TEMPLATE].filter(t => t.enabled && t.template._callbacks.complete)
    const prompts = () => this._lists[PROMPT].filter(p => p.enabled && p.shape && Object.values(p.shape).some(f => f && f[COMPLETABLE]))
    if (!templates().length && !prompts().length) return undefined
    return async (params) => {
      const { ref, argument, context } = params
      let callback
      if (ref.type === 'ref/prompt') {
        const prompt = prompts().find(p => p.name === ref.name)
        const field = prompt && prompt.shape[argument.name]
        callback = field && field[COMPLETABLE] && field[COMPLETABLE].complete
      } else if (ref.type === 'ref/resource') {
        const template = templates().find(t => t.template.uriTemplate === ref.uri)
        callback = template && template.template.completeCallback(argument.name)
      }
      if (!this._sdkErrors) return callback ? await callback(argument.value, context) : []
      // The exact result shapes of the official SDK's McpServer.
      if (!callback) return { completion: { values: [], hasMore: false } }
      const values = await callback(argument.value, context)
      return { completion: { values: values.slice(0, 100), total: values.length, hasMore: values.length > 100 } }
    }
  }

  // -- answering the engine --------------------------------------------------
  _dispatcher (hooks) {
    const server = this
    const signals = this._signals
    const ops = this._ops

    function fail (id, error) {
      if (signals.size) signals.delete(id)
      const n = server._n
      if (!n) return
      const code = error == null ? undefined : error.code
      if (Number.isInteger(code)) {
        n.resolve(id, RPC, JSON.stringify({ code, message: String(error.message), data: error.data }))
      } else {
        n.resolve(id, RAISED, error instanceof Error ? error.message : String(error))
      }
    }

    function toolFail (id, error) {
      // The official SDK turns every throw from a tool into an `isError`
      // result, except the one error that asks the client to open a URL.
      if (server._sdkErrors && !(error != null && error.code === ErrorCode.UrlElicitationRequired)) {
        if (signals.size) signals.delete(id)
        if (server._n) server._n.resolve(id, RAISED, error instanceof Error ? error.message : String(error))
        return
      }
      fail(id, error)
    }

    function finish (entry, id, value, args) {
      if (signals.size) signals.delete(id)
      const n = server._n
      if (!n) return
      if (typeof value === 'string') {
        // The engine wraps text itself: a text block, a text resource, one user message.
        if (!entry.raw) return n.resolve(id, TEXT, value)
      } else if (value instanceof InputRequired) {
        return n.resolve(id, INPUT_REQUIRED, JSON.stringify(value.value))
      }
      n.resolve(id, RAW, JSON.stringify(entry.tool ? toolResult(value) : entry.out(value, args)))
    }

    return function dispatch (kind, a, id, payload) {
      if (kind > COMPLETION) {
        if (kind === MSG_CANCEL) {
          const controller = signals.get(id)
          if (controller) {
            signals.delete(id)
            controller.abort()
          }
        } else if (kind === MSG_OP_OK || kind === MSG_OP_ERR) {
          const waiting = ops.get(a)
          if (waiting) {
            ops.delete(a)
            if (kind === MSG_OP_OK) waiting[0](JSON.parse(payload))
            else waiting[1](rpcError(JSON.parse(payload)))
          }
        } else if (kind === MSG_EXIT) {
          hooks.ended(payload)
        } else if (kind === MSG_STOPPED) {
          hooks.stopped()
        }
        return
      }
      const entry = server._tables[kind][a]
      const failed = entry.tool ? toolFail : fail
      try {
        const args = JSON.parse(payload)
        const value = entry.run(args, id)
        if (value !== null && typeof value === 'object' && typeof value.then === 'function') {
          value.then(v => {
            try {
              finish(entry, id, v, args)
            } catch (e) {
              failed(id, e)
            }
          }, e => failed(id, e))
        } else {
          finish(entry, id, value, args)
        }
      } catch (e) {
        failed(id, e)
      }
    }
  }

  // -- running ---------------------------------------------------------------
  /**
   * Start serving. `transport` is `'http'` (streamable HTTP, the default) or
   * `'stdio'`. Resolves once the listener is bound.
   */
  async listen (options = {}) {
    if (this._n) throw new Error('the server is already listening')
    let transport = options.transport || 'http'
    if (transport === 'streamable-http' || transport === 'streamableHttp') transport = 'http'
    // Everything else in `options` is an HTTP option of the engine.
    const { transport: _t, workers, onError, ...http } = options
    // As in the official SDK, a handler can ask the client over HTTP as well.
    if (this._sdkErrors && http.sampling === undefined) http.sampling = true
    const { spec, tables } = this._build(http)
    if (transport === 'stdio') {
      // Handlers may always ask the client (sampling, elicitation, roots).
      // The engine's two-way transport does not hold requests back behind
      // `initialize`; the barrier does, so piped-in input is served in order.
      if (spec.stdioClientRequests === undefined) spec.stdioClientRequests = true
      if (spec.stdioHandshakeBarrier === undefined) spec.stdioHandshakeBarrier = spec.stdioClientRequests
      // That transport runs each request on a task of its own. Handlers start
      // in the order the requests were read all the same, as in the official SDK.
      if (spec.stdioOrderedDispatch === undefined) spec.stdioOrderedDispatch = spec.stdioClientRequests
    }
    this._tables = tables
    const hooks = {}
    const n = bind(native.start(JSON.stringify(spec), transport,
      workers || Number(process.env.TOWER_MCP_WORKERS) || undefined, this._dispatcher(hooks)))
    this._n = n
    // The engine's thread-safe function does not hold the loop open; this
    // does, until the engine reports that it has stopped.
    const keep = setInterval(noop, 0x7fffffff)
    let ended, stopped
    const closed = new Promise((resolve, reject) => { ended = { resolve, reject } })
    closed.catch(noop)
    const gone = new Promise(resolve => { stopped = resolve })
    hooks.stopped = () => {
      clearInterval(keep)
      stopped()
    }
    // The transport stopped by itself: stdin closed, or it failed.
    hooks.ended = (message) => {
      if (this._n !== n) return
      this._release()
      if (message) {
        const error = new Error(message)
        if (typeof onError === 'function') onError(error)
        else process.stderr.write(`tower-mcp: ${message}\n`)
        ended.reject(error)
      } else {
        ended.resolve()
      }
    }
    const host = http.host || '127.0.0.1'
    const handle = {
      transport,
      host,
      port: n.port,
      url: transport === 'http' ? `http://${host.includes(':') ? `[${host}]` : host}:${n.port}${http.path || '/mcp'}` : undefined,
      closed,
      // Resolves once the listener is closed and the engine's threads are gone.
      close: async () => {
        if (this._n === n) {
          this._release()
          ended.resolve()
        }
        await gone
      }
    }
    this._handle = handle
    return handle
  }

  _release () {
    const n = this._n
    this._n = undefined
    this._handle = undefined
    for (const controller of this._signals.values()) controller.abort()
    this._signals.clear()
    for (const waiting of this._ops.values()) waiting[1](new Error('the server is closed'))
    this._ops.clear()
    if (n) n.stop()
  }

  /**
   * Porting sugar for the official SDK's `connect(transport)`: a stdio
   * transport starts the engine's stdio transport. For HTTP use `listen()`:
   * the engine owns the socket, so there is no transport object to hand over.
   */
  async connect (transport) {
    const name = transport && transport.constructor && transport.constructor.name
    if (name === 'StdioServerTransport') {
      await this.listen({ transport: 'stdio' })
      return
    }
    throw new Error(
      `connect(${name || typeof transport}) is not supported: the engine owns the HTTP socket. ` +
      'Replace the transport and the HTTP framework code with `await server.listen({ port, path })`.')
  }

  /** Stop serving. */
  async close () {
    if (this._handle) await this._handle.close()
  }

  isConnected () {
    return this._n !== undefined
  }

  // -- notifications that no request caused ---------------------------------
  // They reach every HTTP session. Each returns whether a transport took it
  // (false before listen() and over stdio, where a handler's `ctx` is the way).
  _notify (name, args) {
    return this._n ? this._n.notify(name, args === undefined ? undefined : JSON.stringify(args)) : false
  }

  sendToolListChanged () { return this._notify('tools_list_changed') }
  sendResourceListChanged () { return this._notify('resources_list_changed') }
  sendPromptListChanged () { return this._notify('prompts_list_changed') }
  sendResourceUpdated (params) { return this._notify('resource_updated', typeof params === 'string' ? params : params.uri) }
  /** `{ level, data, logger? }`, as in the official SDK. */
  async sendLoggingMessage (params) { return this._notify('log', params) }
}

/**
 * `Server` with the official SDK's defaults: every throw from a tool is an
 * `isError` result carrying the error's message, and the capabilities are the
 * ones the SDK's McpServer would advertise. Pass `dynamic: true` to add,
 * update and remove registrations after `listen()`, as the SDK allows.
 */
class McpServer extends Server {
  constructor (info, options) {
    super(info, options)
    this._sdkErrors = true
    // Advertise what the official SDK's McpServer advertises: logging only
    // when asked for, and no resource subscriptions.
    const capabilities = (options && options.capabilities) || {}
    if (this._options.logging === undefined) this._options.logging = capabilities.logging !== undefined
    if (this._options.resourceSubscriptions === undefined) {
      this._options.resourceSubscriptions = !!(capabilities.resources && capabilities.resources.subscribe)
    }
    // The SDK lists in registration order and answers a call of an unknown
    // tool with an `isError` result.
    if (this._options.registrationOrder === undefined) this._options.registrationOrder = true
    if (this._options.unknownToolResult === undefined) {
      this._options.unknownToolResult = `MCP error ${ErrorCode.InvalidParams}: Tool {name} not found`
    }
  }
}

module.exports = {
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
  engineVersion: native.engineVersion(),
  version: '0.1.0'
}
