'use strict'
// The official TypeScript SDK's server API on the tower-mcp engine, for
// servers that are ported by changing their imports:
//
//   @modelcontextprotocol/sdk/<path>   ->  @tower-mcp/server/sdk/<path>     (SDK 1.x)
//   @modelcontextprotocol/server       ->  @tower-mcp/server/v2             (SDK 2.x)
//   @modelcontextprotocol/server/stdio ->  @tower-mcp/server/v2/stdio
//
// The SDK's low-level `Server` answers each request with one handler per
// method, and its `McpServer` is written on top of that. The same is done
// here, so lists, results and errors come out the way the SDK produces them:
// the engine owns the socket, framing, sessions, the handshake, ping, logging
// levels, cancellation and progress, and passes the bodies of the tool,
// resource and prompt requests to these handlers (`rawMethods` in the spec).

const core = require('./index.js')

const RAW_TOOL = 'tower-mcp.raw'
const RAW_METHODS = ['tools/list', 'tools/call', 'resources/list', 'resources/templates/list', 'resources/read',
  'prompts/list', 'prompts/get', 'completion/complete']

const LATEST_PROTOCOL_VERSION = '2025-11-25'
const DEFAULT_NEGOTIATED_PROTOCOL_VERSION = '2025-03-26'
const SUPPORTED_PROTOCOL_VERSIONS = ['2025-11-25', '2025-06-18', '2025-03-26', '2024-11-05', '2024-10-07']
const JSONRPC_VERSION = '2.0'

const ErrorCode = core.ErrorCode
const ProtocolErrorCode = Object.freeze({ ...ErrorCode, ResourceNotFound: -32002, MissingRequiredClientCapability: -32003 })

/** SDK 1.x: the message carries the code, as the SDK writes it on the wire. */
class McpError extends core.McpError {
  static fromError (code, message, data) {
    return new McpError(code, message, data)
  }
}

/** SDK 2.x: the message is the message. */
class ProtocolError extends Error {
  constructor (code, message, data) {
    super(message)
    this.name = 'ProtocolError'
    this.code = code
    this.data = data
  }

  static fromError (code, message, data) {
    return new ProtocolError(code, message, data)
  }
}

/** SDK 2.x: -32021, the capabilities a request needs and the client did not declare. */
class MissingRequiredClientCapabilityError extends ProtocolError {
  constructor (data, message = `Missing required client capability: ${Object.keys((data && data.requiredCapabilities) || {}).join(', ')}`) {
    super(-32021, message, data)
  }
}

class ResourceNotFoundError extends ProtocolError {
  constructor (uri, message = `Resource not found: ${uri}`) {
    super(ProtocolErrorCode.InvalidParams, message, { uri })
  }

  get uri () { return this.data.uri }
}

class UrlElicitationRequiredError extends ProtocolError {
  constructor (elicitations, message = `URL elicitation${elicitations.length > 1 ? 's' : ''} required`) {
    super(ErrorCode.UrlElicitationRequired, message, { elicitations })
  }

  get elicitations () { return (this.data && this.data.elicitations) || [] }
}

// -- request and notification schemas -----------------------------------------
// `setRequestHandler(ListToolsRequestSchema, ...)` only needs the method name
// of the schema. These stand-ins carry it where the SDK's zod schemas do, and
// accept everything: the engine has already parsed the message.

function schema (method) {
  const literal = { value: method, _def: { value: method, typeName: 'ZodLiteral' } }
  return {
    method,
    shape: { method: literal },
    parse: value => value,
    safeParse: value => ({ success: true, data: value }),
    parseAsync: async value => value,
    safeParseAsync: async value => ({ success: true, data: value })
  }
}

const SCHEMAS = {
  InitializeRequestSchema: 'initialize',
  PingRequestSchema: 'ping',
  ListToolsRequestSchema: 'tools/list',
  CallToolRequestSchema: 'tools/call',
  ListResourcesRequestSchema: 'resources/list',
  ListResourceTemplatesRequestSchema: 'resources/templates/list',
  ReadResourceRequestSchema: 'resources/read',
  SubscribeRequestSchema: 'resources/subscribe',
  UnsubscribeRequestSchema: 'resources/unsubscribe',
  ListPromptsRequestSchema: 'prompts/list',
  GetPromptRequestSchema: 'prompts/get',
  CompleteRequestSchema: 'completion/complete',
  SetLevelRequestSchema: 'logging/setLevel',
  CreateMessageRequestSchema: 'sampling/createMessage',
  ElicitRequestSchema: 'elicitation/create',
  ListRootsRequestSchema: 'roots/list',
  InitializedNotificationSchema: 'notifications/initialized',
  CancelledNotificationSchema: 'notifications/cancelled',
  ProgressNotificationSchema: 'notifications/progress',
  RootsListChangedNotificationSchema: 'notifications/roots/list_changed',
  LoggingMessageNotificationSchema: 'notifications/message',
  ResourceUpdatedNotificationSchema: 'notifications/resources/updated',
  ResourceListChangedNotificationSchema: 'notifications/resources/list_changed',
  ToolListChangedNotificationSchema: 'notifications/tools/list_changed',
  PromptListChangedNotificationSchema: 'notifications/prompts/list_changed',
  // Result schemas are passed to `request()` and `sendRequest()`; nothing is read from them.
  EmptyResultSchema: undefined,
  CallToolResultSchema: undefined,
  CreateMessageResultSchema: undefined,
  ElicitResultSchema: undefined,
  ListRootsResultSchema: undefined,
  ListToolsResultSchema: undefined,
  ListResourcesResultSchema: undefined,
  ReadResourceResultSchema: undefined,
  GetPromptResultSchema: undefined,
  CompleteResultSchema: undefined,
  InitializeResultSchema: undefined
}
const schemas = {}
for (const name in SCHEMAS) schemas[name] = schema(SCHEMAS[name])

/** The method a request schema is for: one of ours, or a zod 3 / zod 4 object schema of the SDK itself. */
function methodOf (target) {
  if (typeof target === 'string') return target
  if (target && typeof target.method === 'string') return target.method
  let shape = target && (target.shape || (target._zod && target._zod.def && target._zod.def.shape) || (target._def && target._def.shape))
  if (typeof shape === 'function') shape = shape()
  const literal = shape && shape.method
  if (literal) {
    const def = (literal._zod && literal._zod.def) || literal._def || {}
    const value = literal.value !== undefined ? literal.value : def.value !== undefined ? def.value : def.values && def.values[0]
    if (typeof value === 'string') return value
  }
  throw new Error('Schema is missing a method literal')
}

// -- URI templates --------------------------------------------------------------

const OPERATORS = ['+', '#', '.', '/', '?', '&']
const escapeRegExp = text => text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')

/** RFC 6570 templates the way the SDK matches and expands them. */
class UriTemplate {
  static isTemplate (text) {
    return /\{[^}\s]+\}/.test(text)
  }

  constructor (template) {
    this.template = template
    this.parts = []
    let text = ''
    for (let i = 0; i < template.length;) {
      if (template[i] !== '{') {
        text += template[i++]
        continue
      }
      if (text) this.parts.push(text)
      text = ''
      const end = template.indexOf('}', i)
      if (end === -1) throw new Error('Unclosed template expression')
      const expr = template.slice(i + 1, end)
      const operator = OPERATORS.find(op => expr.startsWith(op)) || ''
      // A name may end in the explode modifier.
      const names = expr.slice(operator.length).split(',')
        .map(name => name.trim()).map(name => name.endsWith('*') ? name.slice(0, -1) : name).filter(Boolean)
      this.parts.push({ name: names[0], operator, names, exploded: expr.includes('*') })
      i = end + 1
    }
    if (text) this.parts.push(text)
  }

  toString () { return this.template }

  get variableNames () {
    return this.parts.flatMap(part => typeof part === 'string' ? [] : part.names)
  }

  expand (variables) {
    let result = ''
    let hasQuery = false
    for (const part of this.parts) {
      if (typeof part === 'string') {
        result += part
        continue
      }
      const encode = value => part.operator === '+' || part.operator === '#' ? encodeURI(value) : encodeURIComponent(value)
      let expanded = ''
      if (part.operator === '?' || part.operator === '&') {
        const pairs = part.names.filter(name => variables[name] !== undefined).map(name => {
          const value = variables[name]
          return `${name}=${Array.isArray(value) ? value.map(encode).join(',') : encode(String(value))}`
        })
        if (pairs.length) expanded = (hasQuery ? '&' : part.operator) + pairs.join('&')
        if (pairs.length) hasQuery = true
      } else if (part.names.length > 1) {
        const values = part.names.map(name => variables[name]).filter(v => v !== undefined)
        expanded = values.map(v => Array.isArray(v) ? v[0] : v).join(',')
      } else if (variables[part.name] !== undefined) {
        const value = variables[part.name]
        const encoded = (Array.isArray(value) ? value : [value]).map(encode)
        expanded = part.operator === '#' ? '#' + encoded.join(',')
          : part.operator === '.' ? '.' + encoded.join('.')
            : part.operator === '/' ? '/' + encoded.join('/') : encoded.join(',')
      }
      result += expanded
    }
    return result
  }

  match (uri) {
    if (!this._regex) {
      let pattern = '^'
      const names = []
      for (const part of this.parts) {
        if (typeof part === 'string') {
          pattern += escapeRegExp(part)
        } else if (part.operator === '?' || part.operator === '&') {
          part.names.forEach((name, i) => {
            pattern += (i === 0 ? '\\' + part.operator : '&') + escapeRegExp(name) + '=([^&]+)'
            names.push({ name, exploded: part.exploded })
          })
        } else {
          const one = part.exploded ? '([^/,]+(?:,[^/,]+)*)' : '([^/,]+)'
          pattern += part.operator === '' ? one
            : part.operator === '+' || part.operator === '#' ? '(.+)'
              : part.operator === '.' ? '\\.([^/,]+)'
                : part.operator === '/' ? '/' + one : '([^/]+)'
          names.push({ name: part.name, exploded: part.exploded })
        }
      }
      this._regex = new RegExp(pattern + '$')
      this._names = names
    }
    const found = uri.match(this._regex)
    if (!found) return null
    const result = {}
    this._names.forEach(({ name, exploded }, i) => {
      const value = found[i + 1]
      result[name] = exploded && value.includes(',') ? value.split(',') : value
    })
    return result
  }
}

class ResourceTemplate {
  constructor (uriTemplate, callbacks) {
    this._uriTemplate = typeof uriTemplate === 'string' ? new UriTemplate(uriTemplate) : uriTemplate
    this._callbacks = callbacks || {}
  }

  get uriTemplate () { return this._uriTemplate }
  get listCallback () { return this._callbacks.list }
  completeCallback (variable) { return this._callbacks.complete ? this._callbacks.complete[variable] : undefined }
}

// -- transports -------------------------------------------------------------------
// The engine owns the socket, so a transport object is only a description of
// where to serve. `connect()` starts the engine's transport from it.

class StdioServerTransport {
  async start () {}
  async close () { if (this._close) await this._close() }
}

/**
 * Streamable HTTP. The SDK's transport is handed each request by the HTTP
 * framework of the server; here the engine listens itself, so say where:
 * `new StreamableHTTPServerTransport({ port, host, path })`. Other engine HTTP
 * options (`auth`, `allowedOrigins`, ...) are accepted in the same object; the
 * SDK's own options (`sessionIdGenerator`, `enableJsonResponse`, ...) are
 * accepted and not needed.
 */
class StreamableHTTPServerTransport {
  constructor (options = {}) {
    const { sessionIdGenerator, onsessioninitialized, onsessionclosed, enableJsonResponse, eventStore, enableDnsRebindingProtection, retryInterval, ...http } = options
    this._http = http
    if (enableJsonResponse !== undefined && http.sseResponses === undefined) this._http.sseResponses = !enableJsonResponse
    this.sessionId = undefined
  }

  async start () {}
  async close () { if (this._close) await this._close() }

  async handleRequest () {
    throw new Error('StreamableHTTPServerTransport.handleRequest: the tower-mcp engine listens itself. ' +
      'Remove the HTTP framework code and connect with `new StreamableHTTPServerTransport({ port, host, path })`.')
  }
}

// -- zod ------------------------------------------------------------------------

let mrtrModule
const mrtr = () => (mrtrModule = mrtrModule || require('./sdk-mrtr.js'))

let resultsModule
const results = () => (resultsModule = resultsModule || require('./sdk-results.js'))

let zod
const compile = (input, what, io) => (zod = zod || require('./zod.js')).compile(input, what, io)

function isZodLike (value) {
  return value !== null && typeof value === 'object' && typeof value.parse === 'function' && typeof value.safeParse === 'function'
}

function isSchemaInstance (value) {
  return '_def' in value || '_zod' in value || isZodLike(value)
}

function isRawShape (value) {
  if (typeof value !== 'object' || value === null || isSchemaInstance(value)) return false
  return Object.keys(value).length === 0 || Object.values(value).some(isZodLike)
}

const COMPLETABLE = Symbol.for('mcp.completable')
const completerOf = field => field && typeof field === 'object' && COMPLETABLE in field ? field[COMPLETABLE].complete : undefined

function unwrapOptional (field) {
  if (!field || typeof field !== 'object') return field
  const def = (field._zod && field._zod.def) || field._def
  if (def && (def.type === 'optional' || def.typeName === 'ZodOptional') && def.innerType) return def.innerType
  return field
}

/**
 * What the two SDK generations need of a schema: the JSON Schema to list,
 * `parse` (rejects with the SDK's wording), the shape and the prompt
 * arguments. 1.x converts like the SDK's `toJsonSchemaCompat`; 2.x goes
 * through the Standard Schema interface, as that SDK does.
 */
function schemaOf (input, what, io, v2) {
  if (!v2) return compile(input, what, io)
  let standard = input
  if (isRawShape(input)) {
    zod = zod || require('./zod.js')
    const z = zod.z4classic() || zod.z4()
    if (!z) throw new Error(`${what}: cannot load zod to wrap the raw shape; pass z.object({...})`)
    standard = z.object(input)
  }
  const std = standard['~standard']
  if (!std || !std.jsonSchema) {
    throw new Error(`${what}: the schema does not implement Standard JSON Schema (zod >= 4.2.0 does)`)
  }
  let json = std.jsonSchema[io]({ target: 'draft-2020-12' })
  if (io === 'input') {
    if (json.type !== undefined && json.type !== 'object') {
      throw new Error(`MCP tool and prompt schemas must describe objects (got type: ${JSON.stringify(json.type)}).`)
    }
    json = { type: 'object', ...json }
  } else if (json.type === undefined && ('properties' in json || 'required' in json || 'additionalProperties' in json)) {
    json = { type: 'object', ...json }
  }
  const issue = i => !i.path || !i.path.length
    ? i.message
    : `${i.path.map(p => String(typeof p === 'object' ? p.key : p)).join('.')}: ${i.message}`
  let shape = standard.shape
  if (!shape || typeof shape !== 'object') shape = undefined
  return {
    json,
    shape,
    parse: async (value) => {
      const result = await std.validate(value)
      if (result.issues && result.issues.length) throw new Error(result.issues.map(issue).join(', '))
      return result.value
    },
    arguments: () => Object.entries(json.properties || {}).map(([name, prop]) => {
      const argument = { name, required: (json.required || []).includes(name) }
      if (prop && prop.description !== undefined) argument.description = prop.description
      return argument
    })
  }
}

// -- the low-level server -----------------------------------------------------------

let storage
function requestStorage () {
  if (!storage) storage = new (require('node:async_hooks').AsyncLocalStorage)()
  return storage
}

const EMPTY_OBJECT_JSON_SCHEMA = { type: 'object', properties: {} }

function merge (base, extra) {
  const out = { ...base }
  for (const key in extra) {
    const value = extra[key]
    out[key] = value && typeof value === 'object' && !Array.isArray(value) && out[key] && typeof out[key] === 'object'
      ? { ...out[key], ...value }
      : value
  }
  return out
}

/** The request context of SDK 2.x handlers, over the engine's. */
function contextV2 (server, ctx, method) {
  const out = {
    sessionId: ctx.sessionId,
    mcpReq: {
      id: ctx.requestId,
      method,
      _meta: ctx._meta,
      signal: ctx.signal,
      get inputResponses () { return ctx.inputResponses || undefined },
      requestState: () => ctx.requestState || undefined,
      send: request => ctx.sendRequest(request),
      notify: notification => ctx.sendNotification(notification),
      log: async (level, data, logger) => { if (server._capabilities.logging) ctx.log(level, data, logger) },
      elicitInput: params => server.elicitInput(params),
      requestSampling: params => server.createMessage(params)
    },
    http: undefined
  }
  const authInfo = ctx.authInfo
  if (authInfo) out.http = { authInfo }
  return out
}

/**
 * The SDK's low-level `Server`: one handler per request method.
 * `new Server({ name, version }, { capabilities, instructions })`, then
 * `setRequestHandler(ListToolsRequestSchema, handler)` and `connect(transport)`.
 */
class Server {
  constructor (serverInfo, options = {}) {
    this._serverInfo = serverInfo || {}
    this._options = options || {}
    this._capabilities = { ...(this._options.capabilities || {}) }
    this._instructions = this._options.instructions
    this._requestHandlers = new Map()
    this._notificationHandlers = new Map()
    this._v2 = false
    this._engine = undefined
    this._transport = undefined
    this._seen = false
    this._clientCapabilities = undefined
    this._clientVersion = undefined
    // The SDK parses the result of `tools/call` with its schema since 1.24;
    // before that it sent whatever the handler returned. A server that pins
    // the protocol list of an older SDK (see `handshakeVersions` below) is
    // served as that SDK served it; `toolResultValidation` says it outright.
    const versions = this._options.supportedProtocolVersions
    this._checksToolResults = this._options.toolResultValidation !== undefined
      ? !!this._options.toolResultValidation
      : !(Array.isArray(versions) && versions.length > 0 && !versions.includes('2025-11-25'))
    this.onclose = undefined
    this.onerror = undefined
    this.oninitialized = undefined
  }

  get transport () { return this._transport }

  // -- handlers ---------------------------------------------------------------
  setRequestHandler (target, handler) {
    const method = methodOf(target)
    this.assertRequestHandlerCapability(method)
    this._requestHandlers.set(method, handler)
  }

  removeRequestHandler (method) {
    this._requestHandlers.delete(methodOf(method))
  }

  assertCanSetRequestHandler (method) {
    method = methodOf(method)
    if (this._requestHandlers.has(method)) {
      throw new Error(`A request handler for ${method} already exists, which would be overridden`)
    }
  }

  assertRequestHandlerCapability (method) {
    const need = method.startsWith('tools/') ? 'tools'
      : method.startsWith('resources/') ? 'resources'
        : method.startsWith('prompts/') ? 'prompts'
          : method === 'completion/complete' ? 'completions'
            : method === 'logging/setLevel' ? 'logging' : undefined
    if (need && !this._capabilities[need]) {
      throw new Error(`Server does not support ${need} (required for ${method})`)
    }
  }

  /**
   * Client notifications are consumed by the engine. `notifications/initialized`
   * handlers (and `oninitialized`) run when the notification arrives over
   * stdio, and over HTTP when the first request after the handshake does;
   * the others are kept but never called.
   */
  setNotificationHandler (target, handler) {
    this._notificationHandlers.set(methodOf(target), handler)
  }

  removeNotificationHandler (method) {
    this._notificationHandlers.delete(methodOf(method))
  }

  registerCapabilities (capabilities) {
    if (this._transport) throw new Error('Cannot register capabilities after connecting to transport')
    this._capabilities = merge(this._capabilities, capabilities)
  }

  getCapabilities () { return this._capabilities }

  getClientCapabilities () {
    const ctx = this._context()
    if (ctx) this._clientCapabilities = ctx.clientCapabilities || this._clientCapabilities
    return this._clientCapabilities
  }

  getClientVersion () {
    const ctx = this._context()
    if (ctx) this._clientVersion = ctx.clientInfo || this._clientVersion
    return this._clientVersion
  }

  getNegotiatedProtocolVersion () { return undefined }

  // -- serving ----------------------------------------------------------------
  /** The spec options for the engine that follow from the declared capabilities. */
  _engineOptions () {
    const caps = this._capabilities
    const info = this._serverInfo
    const options = {
      name: info.name,
      version: info.version,
      title: info.title,
      description: info.description,
      websiteUrl: info.websiteUrl,
      icons: info.icons,
      instructions: this._instructions,
      logging: caps.logging !== undefined,
      toolsListChanged: !!(caps.tools && caps.tools.listChanged),
      resourcesListChanged: !!(caps.resources && caps.resources.listChanged),
      promptsListChanged: !!(caps.prompts && caps.prompts.listChanged),
      resourceSubscriptions: !!(caps.resources && caps.resources.subscribe),
      // A server's own `initialize` handler answers the handshake, as in the SDK.
      // Its own subscribe handlers keep the subscriptions; without them the engine does.
      // What a handler returns is sent as it is (`verbatim`): the SDK does not
      // check the results of these requests, `tools/call` aside (`_handle`).
      rawMethods: { tool: RAW_TOOL, verbatim: true, methods: [...RAW_METHODS, 'notifications/initialized', ...['initialize', 'resources/subscribe', 'resources/unsubscribe'].filter(method => this._requestHandlers.has(method))] },
      keepLastContext: true,
      // The SDK's own option (1.26 and later). A port of a server written for
      // an older SDK passes that SDK's list to answer `initialize` as before.
      handshakeVersions: this._options.supportedProtocolVersions,
      ...(this._options.engine || {})
    }
    // A capability without anything registered in the engine's own tables
    // is advertised by attaching that kind's (empty) registry.
    const kinds = ['resources', 'prompts'].filter(kind => caps[kind])
    if (kinds.length) {
      options.dynamic = true
      options.dynamicKinds = kinds
    }
    for (const key in options) if (options[key] === undefined) delete options[key]
    return options
  }

  async connect (transport) {
    if (this._engine) throw new Error('Already connected to a transport. Call close() before connecting to a new transport.')
    const engine = new core.Server(this._engineOptions())
    engine.tool(RAW_TOOL, { inputSchema: { type: 'object' }, skipInputValidation: true }, (args, ctx) => this._dispatch(args, ctx))
    if (this._requestHandlers.has('completion/complete')) {
      // Registered for the capability; the request itself arrives like the others.
      engine.completion((params, ctx) => this._handle('completion/complete', params, ctx))
    }
    const kind = transport && transport.constructor && transport.constructor.name
    const http = transport && transport._http
    const options = http
      ? { sampling: true, ...http }
      : kind === 'StdioServerTransport' || transport instanceof StdioServerTransport || transport === undefined || transport === 'stdio'
        ? { transport: 'stdio' }
        : undefined
    if (!options) {
      throw new Error(`connect(${kind || typeof transport}): use StdioServerTransport or StreamableHTTPServerTransport from this package`)
    }
    options.onError = error => {
      if (this.onerror) this.onerror(error)
      else process.stderr.write(`tower-mcp: ${error.message}\n`)
    }
    this._engine = engine
    this._transport = transport || new StdioServerTransport()
    const handle = await engine.listen(options)
    if (transport && typeof transport === 'object') {
      transport._close = () => this.close()
      if (handle.url) transport.url = handle.url
    }
    handle.closed.then(() => this._closed(engine), () => this._closed(engine))
  }

  _closed (engine) {
    if (this._engine !== engine) return
    this._engine = undefined
    this._transport = undefined
    this._seen = false
    if (this.onclose) this.onclose()
  }

  async close () {
    const engine = this._engine
    if (!engine) return
    await engine.close()
    this._closed(engine)
  }

  // -- answering ----------------------------------------------------------------
  _context () {
    // A timer started in a handler still sees that handler's context after
    // the request was answered; then it is no longer the way to the client.
    const current = storage && storage.getStore()
    if (current && !current._answered) return current
    // Outside a handler: the context of the latest request reaches the client.
    return this._engine && this._seen ? new core.Context(this._engine, 0) : undefined
  }

  _first (ctx, now) {
    this._seen = true
    this._clientCapabilities = ctx.clientCapabilities || undefined
    this._clientVersion = ctx.clientInfo || undefined
    const notify = this._notificationHandlers.get('notifications/initialized')
    for (const callback of [this.oninitialized, notify && (() => notify({ method: 'notifications/initialized' }))]) {
      if (!callback) continue
      // After the current request has its context, as the SDK's callback
      // runs after the handshake. `now`: the engine said the handshake is
      // over, before it serves the request that follows.
      const soon = now ? run => run() : queueMicrotask
      soon(() => {
        try {
          const result = requestStorage().run(undefined, callback)
          if (result && typeof result.catch === 'function') result.catch(error => this.onerror && this.onerror(error))
        } catch (error) {
          if (this.onerror) this.onerror(error)
        }
      })
    }
  }

  /** The wire error of anything a handler threw, as the SDK's protocol layer maps it. */
  _wireError (error) {
    const code = error != null && Number.isSafeInteger(error.code) ? error.code : ErrorCode.InternalError
    const wire = new Error((error != null && error.message) || 'Internal error')
    wire.code = code
    if (error != null && error.data !== undefined) wire.data = error.data
    return wire
  }

  async _handle (method, params, ctx) {
    if (!this._seen && method !== 'initialize') this._first(ctx)
    const handler = this._requestHandlers.get(method)
    if (!handler) {
      const error = new Error('Method not found')
      error.code = ErrorCode.MethodNotFound
      throw error
    }
    if (params == null) params = {}
    else if (params.arguments === null) delete params.arguments
    if (method === 'tools/call' && params.arguments !== undefined &&
        (typeof params.arguments !== 'object' || Array.isArray(params.arguments))) {
      // The SDK refuses the request while parsing it, before any handler.
      // 1.x reports its failed parse as an internal error, 2.x as invalid params.
      const error = new Error('Invalid params: `arguments` must be an object')
      error.code = this._v2 ? ErrorCode.InvalidParams : ErrorCode.InternalError
      throw error
    }
    const request = { method, params }
    const extra = this._v2 ? contextV2(this, ctx, method) : ctx
    try {
      return await requestStorage().run(ctx, async () => {
        let result = await handler(request, extra)
        const shim = this._v2 && result != null && result.resultType === 'input_required' &&
          mrtr().INPUT_REQUIRED_METHODS.has(method) && (this._options.inputRequired || {}).legacyShim !== false
        if (shim) result = await this._inputRequired(method, handler, request, extra, result)
        if (method !== 'tools/call' || !this._checksToolResults) return result
        // A question for the client (2026-07-28) is not a tool result.
        if (this._v2 && result != null && result.resultType === 'input_required') return result
        try {
          // 2026-07-28 allows any JSON value as `structuredContent`; looked up only when it matters.
          const loose = this._v2 && result != null && result.structuredContent !== undefined && ctx.perRequestMeta !== null
          return results().callToolResult(result, this._v2, loose)
        } catch (error) {
          throw new (this._v2 ? ProtocolError : McpError)(ErrorCode.InvalidParams, error.message)
        }
      })
    } catch (error) {
      throw this._wireError(error)
    } finally {
      ctx._answered = true
    }
  }

  async _dispatch (args, ctx) {
    if (args.method === 'notifications/initialized') {
      if (!this._seen) this._first(ctx, true)
      return { content: [], structuredContent: {} }
    }
    // `{ result }`: the engine sends it as it is, whatever it is (`verbatim`).
    return { content: [], structuredContent: { result: await this._handle(args.method, args.params, ctx) } }
  }

  // -- talking to the client ----------------------------------------------------
  _need () {
    const ctx = this._context()
    if (!ctx) throw new Error('Not connected')
    // The SDK numbers its requests to the client from 0 (see `_inputRequired`).
    this._requestCount = (this._requestCount || 0) + 1
    return ctx
  }

  /** SDK 2.x: a handler returned `inputRequired(...)`; ask the client and call it again (sdk-mrtr.js). */
  _inputRequired (method, handler, request, extra, result) {
    return mrtr().fulfill({
      options: this._options,
      getClientCapabilities: () => this.getClientCapabilities(),
      createMessage: params => this.createMessage(params),
      elicitInput: params => this.elicitInput(params),
      listRoots: params => this.listRoots(params),
      nextRequestId: () => this._requestCount || 0,
      onerror: error => this.onerror && this.onerror(error)
    }, method, handler, request, extra, result)
  }

  /** Any server-to-client request: `request({ method, params })`. */
  async request (request) {
    // As the SDK writes it: no params given, no `params` member.
    return this._need().request(request.method, request.params === undefined ? null : request.params)
  }

  async ping () { return this.request({ method: 'ping' }) }
  async createMessage (params) {
    if (!this._v2) return this._need().sample(params)
    // 2.x parses the client's answer with its schema, so the members come out
    // in the schema's order, then whatever else was sent (a server may print the result).
    const result = await this._need().request('sampling/createMessage', params)
    if (result === null || typeof result !== 'object') return result
    const ordered = {}
    for (const key of ['_meta', 'model', 'stopReason', 'role', 'content']) if (key in result) ordered[key] = result[key]
    return Object.assign(ordered, result)
  }

  async elicitInput (params) { return this._need().elicit(params.mode === undefined ? { mode: 'form', ...params } : params) }
  async listRoots (params) { return this._need().request('roots/list', params === undefined ? null : params) }

  async notification (notification) {
    const ctx = this._context()
    // A server with its own subscribe handlers decides alone who hears of an
    // update. The engine only tells the URIs subscribed in its own tables, so
    // over stdio the notification goes past it.
    if (ctx && notification.method === 'notifications/resources/updated' &&
        this._requestHandlers.has('resources/subscribe') && ctx._op('notify_raw', notification)) return
    if (ctx) return ctx.sendNotification(notification)
    // Before the first request only the HTTP transport can deliver.
    const params = notification.params || {}
    const engine = this._engine
    if (!engine) return
    switch (notification.method) {
      case 'notifications/tools/list_changed': return void engine.sendToolListChanged()
      case 'notifications/resources/list_changed': return void engine.sendResourceListChanged()
      case 'notifications/prompts/list_changed': return void engine.sendPromptListChanged()
      case 'notifications/resources/updated': return void engine.sendResourceUpdated(params)
      case 'notifications/message': return void engine.sendLoggingMessage(params)
      default:
    }
  }

  async sendLoggingMessage (params) {
    if (this._capabilities.logging) return this.notification({ method: 'notifications/message', params })
  }

  async sendResourceUpdated (params) { return this.notification({ method: 'notifications/resources/updated', params }) }
  async sendResourceListChanged () { return this.notification({ method: 'notifications/resources/list_changed' }) }
  async sendToolListChanged () { return this.notification({ method: 'notifications/tools/list_changed' }) }
  async sendPromptListChanged () { return this.notification({ method: 'notifications/prompts/list_changed' }) }
}

// -- McpServer ------------------------------------------------------------------------

const EMPTY_COMPLETION_RESULT = { completion: { values: [], hasMore: false } }

function completionResult (suggestions) {
  return { completion: { values: suggestions.slice(0, 100), total: suggestions.length, hasMore: suggestions.length > 100 } }
}

function toolError (message) {
  return { content: [{ type: 'text', text: message }], isError: true }
}

/**
 * The SDK's `McpServer`, written on the low-level server the way the SDK
 * writes it. `v2` picks the generation where the two differ: errors
 * (`McpError` / `ProtocolError`), the unknown-tool answer, schema conversion
 * and the shape of the handler context.
 */
function defineMcpServer (v2) {
  const Fail = v2 ? ProtocolError : McpError
  const invalid = message => new Fail(ErrorCode.InvalidParams, message)

  return class McpServer {
    constructor (serverInfo, options) {
      this.server = new (v2 ? ServerV2 : Server)(serverInfo, options)
      this.server._v2 = v2
      this._registeredResources = {}
      this._registeredResourceTemplates = {}
      this._registeredTools = {}
      this._registeredPrompts = {}
      this._initialized = {}
      const caps = (options && options.capabilities) || {}
      if (caps.tools) this._toolHandlers()
      if (caps.resources) this._resourceHandlers()
      if (caps.prompts) this._promptHandlers()
    }

    async connect (transport) { return this.server.connect(transport) }
    async close () { return this.server.close() }
    isConnected () { return this.server.transport !== undefined }

    _once (kind, methods, capability) {
      if (this._initialized[kind]) return false
      for (const method of methods) this.server.assertCanSetRequestHandler(method)
      this.server.registerCapabilities(capability)
      return (this._initialized[kind] = true)
    }

    // -- tools ----------------------------------------------------------------
    _toolHandlers () {
      if (!this._once('tools', ['tools/list', 'tools/call'], { tools: { listChanged: true } })) return
      this.server.setRequestHandler('tools/list', () => ({
        tools: Object.entries(this._registeredTools).filter(([, tool]) => tool.enabled).map(([name, tool]) => {
          const definition = {
            name,
            title: tool.title,
            description: tool.description,
            inputSchema: tool._input ? tool._input.json : EMPTY_OBJECT_JSON_SCHEMA,
            annotations: tool.annotations,
            icons: tool.icons,
            execution: tool.execution,
            _meta: tool._meta
          }
          if (tool._output) definition.outputSchema = tool._output.json
          return definition
        })
      }))
      this.server.setRequestHandler('tools/call', async (request, extra) => {
        const name = request.params.name
        const tool = this._registeredTools[name]
        const lookup = () => {
          if (!tool) throw invalid(`Tool ${name} not found`)
          if (!tool.enabled) throw invalid(`Tool ${name} disabled`)
        }
        // 2.x answers these two with the JSON-RPC error; 1.x folds every
        // failure but one into an `isError` result.
        if (v2) lookup()
        try {
          if (!v2) lookup()
          let args
          if (tool._input) {
            args = await tool._input.parse(request.params.arguments === undefined ? {} : request.params.arguments).catch(error => {
              throw invalid(`Input validation error: Invalid arguments for tool ${name}: ${error.message}`)
            })
          }
          let result = await (tool._input ? tool.handler(args, extra) : tool.handler(extra))
          // A question for the client, not the tool's result (sdk-mrtr.js).
          if (v2 && result != null && result.resultType === 'input_required') return result
          if (tool._output && result && !result.isError && (v2 || 'content' in result)) {
            if (result.structuredContent === undefined || (!v2 && !result.structuredContent)) {
              throw invalid(`Output validation error: Tool ${name} has an output schema but no structured content was provided`)
            }
            await tool._output.parse(result.structuredContent).catch(error => {
              throw invalid(`Output validation error: Invalid structured content for tool ${name}: ${error.message}`)
            })
          }
          if (!v2) return result
          // 2.x reads the result here, so a tool that returned none fails like any tool that throws.
          if (result.content === undefined && result.structuredContent !== undefined &&
              !('task' in result || 'inputRequests' in result || 'requestState' in result)) {
            result = { ...result, content: [{ type: 'text', text: JSON.stringify(result.structuredContent) }] }
          }
          return this.server.projectCallToolResult(result, tool._output && tool._output.json)
        } catch (error) {
          if (error != null && error.code === ErrorCode.UrlElicitationRequired) throw error
          return toolError(error instanceof Error ? error.message : String(error))
        }
      })
    }

    _createTool (name, config, handler) {
      if (this._registeredTools[name]) throw new Error(`Tool ${name} is already registered`)
      const schemaFor = (given, io) => {
        if (!given) return undefined
        if (!isRawShape(given) && !isSchemaInstance(given) && !(v2 && given['~standard'])) {
          throw new Error('inputSchema must be a Zod schema or raw shape, received an unrecognized object')
        }
        return schemaOf(given, `tool ${name}`, io, v2)
      }
      const tool = {
        title: config.title,
        description: config.description,
        inputSchema: config.inputSchema,
        outputSchema: config.outputSchema,
        annotations: config.annotations,
        icons: config.icons,
        execution: v2 ? undefined : { taskSupport: 'forbidden' },
        _meta: config._meta,
        handler,
        enabled: true,
        _input: schemaFor(config.inputSchema, 'input'),
        _output: schemaFor(config.outputSchema, 'output'),
        disable: () => tool.update({ enabled: false }),
        enable: () => tool.update({ enabled: true }),
        remove: () => tool.update({ name: null }),
        update: (updates) => {
          if (updates.name !== undefined && updates.name !== name) {
            delete this._registeredTools[name]
            if (updates.name) this._registeredTools[updates.name] = tool
            name = updates.name
          }
          for (const key of ['title', 'description', 'annotations', '_meta', 'enabled', 'icons']) {
            if (updates[key] !== undefined) tool[key] = updates[key]
          }
          if (updates.paramsSchema !== undefined) {
            tool.inputSchema = updates.paramsSchema
            tool._input = schemaFor(updates.paramsSchema, 'input')
          }
          if (updates.outputSchema !== undefined) {
            tool.outputSchema = updates.outputSchema
            tool._output = schemaFor(updates.outputSchema, 'output')
          }
          if (updates.callback !== undefined) tool.handler = updates.callback
          this.sendToolListChanged()
        }
      }
      this._registeredTools[name] = tool
      this._toolHandlers()
      this.sendToolListChanged()
      return tool
    }

    /** `tool(name, [description], [paramsSchema], [annotations], cb)`, as in SDK 1.x. */
    tool (name, ...rest) {
      const config = {}
      if (typeof rest[0] === 'string') config.description = rest.shift()
      if (rest.length > 1) {
        const first = rest[0]
        if (isRawShape(first)) {
          config.inputSchema = rest.shift()
          if (rest.length > 1 && typeof rest[0] === 'object' && rest[0] !== null && !isRawShape(rest[0])) {
            config.annotations = rest.shift()
          }
        } else if (typeof first === 'object' && first !== null) {
          if (Object.values(first).some(v => typeof v === 'object' && v !== null)) {
            throw new Error(`Tool ${name} expected a Zod schema or ToolAnnotations, but received an unrecognized object`)
          }
          config.annotations = rest.shift()
        }
      }
      return this._createTool(name, config, rest[0])
    }

    registerTool (name, config, cb) {
      return this._createTool(name, config || {}, cb)
    }

    // -- completion ---------------------------------------------------------------
    _completionHandler () {
      if (!this._once('completions', ['completion/complete'], { completions: {} })) return
      this.server.setRequestHandler('completion/complete', async (request) => {
        const { ref, argument, context } = request.params
        let completer
        if (ref.type === 'ref/prompt') {
          const prompt = this._registeredPrompts[ref.name]
          if (!prompt) throw invalid(`Prompt ${ref.name} not found`)
          if (!prompt.enabled) throw invalid(`Prompt ${ref.name} disabled`)
          const field = prompt._args && prompt._args.shape && prompt._args.shape[argument.name]
          completer = completerOf(v2 ? unwrapOptional(field) : field)
        } else if (ref.type === 'ref/resource') {
          const template = Object.values(this._registeredResourceTemplates)
            .find(t => t.resourceTemplate.uriTemplate.toString() === ref.uri)
          if (!template) {
            if (this._registeredResources[ref.uri]) return EMPTY_COMPLETION_RESULT
            throw invalid(`Resource template ${ref.uri} not found`)
          }
          completer = template.resourceTemplate.completeCallback(argument.name)
        } else {
          throw invalid(`Invalid completion reference: ${ref}`)
        }
        return completer ? completionResult(await completer(argument.value, context)) : EMPTY_COMPLETION_RESULT
      })
    }

    // -- resources ----------------------------------------------------------------
    _resourceHandlers () {
      if (!this._once('resources', ['resources/list', 'resources/templates/list', 'resources/read'], { resources: { listChanged: true } })) return
      this.server.setRequestHandler('resources/list', async (request, extra) => {
        const resources = Object.entries(this._registeredResources).filter(([, resource]) => resource.enabled)
          .map(([uri, resource]) => ({ uri, name: resource.name, ...resource.metadata }))
        const listed = []
        for (const template of Object.values(this._registeredResourceTemplates)) {
          if (!template.resourceTemplate.listCallback) continue
          const result = await template.resourceTemplate.listCallback(extra)
          for (const resource of result.resources) listed.push({ ...template.metadata, ...resource })
        }
        return { resources: [...resources, ...listed] }
      })
      this.server.setRequestHandler('resources/templates/list', async () => ({
        resourceTemplates: Object.entries(this._registeredResourceTemplates).map(([name, template]) => ({
          name,
          uriTemplate: template.resourceTemplate.uriTemplate.toString(),
          ...template.metadata
        }))
      }))
      this.server.setRequestHandler('resources/read', async (request, extra) => {
        let uri
        try {
          uri = new URL(request.params.uri)
        } catch (error) {
          if (!v2) throw error
          throw new ProtocolError(ErrorCode.InvalidParams, `Resource URI ${request.params.uri} is invalid`,
            { uri: request.params.uri, reason: 'invalid_uri' })
        }
        let resource = this._registeredResources[uri.toString()]
        if (!resource && v2) {
          const same = Object.entries(this._registeredResources).find(([key]) => {
            try {
              return new URL(key).href === uri.href
            } catch {
              return false
            }
          })
          resource = same && same[1]
        }
        if (resource) {
          if (!resource.enabled) throw invalid(`Resource ${uri} disabled`)
          return resource.readCallback(uri, extra)
        }
        for (const template of Object.values(this._registeredResourceTemplates)) {
          const variables = template.resourceTemplate.uriTemplate.match(uri.toString())
          if (variables) {
            if (v2 && !template.enabled) throw invalid(`Resource template ${template.resourceTemplate.uriTemplate} disabled`)
            return template.readCallback(uri, variables, extra)
          }
        }
        if (v2) throw new ResourceNotFoundError(request.params.uri)
        throw invalid(`Resource ${uri} not found`)
      })
    }

    _createResource (name, title, target, metadata, readCallback) {
      if (typeof target === 'string') {
        if (this._registeredResources[target]) throw new Error(`Resource ${target} is already registered`)
        let uri = target
        const resource = {
          name,
          title,
          metadata,
          readCallback,
          enabled: true,
          disable: () => resource.update({ enabled: false }),
          enable: () => resource.update({ enabled: true }),
          remove: () => resource.update({ uri: null }),
          update: (updates) => {
            if (updates.uri !== undefined && updates.uri !== uri) {
              delete this._registeredResources[uri]
              if (updates.uri) this._registeredResources[updates.uri] = resource
              uri = updates.uri
            }
            for (const key of ['name', 'title', 'metadata', 'enabled']) if (updates[key] !== undefined) resource[key] = updates[key]
            if (v2 && updates.title !== undefined) resource.metadata = { ...resource.metadata, title: updates.title }
            if (updates.callback !== undefined) resource.readCallback = updates.callback
            this.sendResourceListChanged()
          }
        }
        this._registeredResources[uri] = resource
        this._resourceHandlers()
        this.sendResourceListChanged()
        return resource
      }
      if (this._registeredResourceTemplates[name]) throw new Error(`Resource template ${name} is already registered`)
      const template = {
        resourceTemplate: target,
        title,
        metadata,
        readCallback,
        enabled: true,
        disable: () => template.update({ enabled: false }),
        enable: () => template.update({ enabled: true }),
        remove: () => template.update({ name: null }),
        update: (updates) => {
          if (updates.name !== undefined && updates.name !== name) {
            delete this._registeredResourceTemplates[name]
            if (updates.name) this._registeredResourceTemplates[updates.name] = template
            name = updates.name
          }
          for (const key of ['title', 'metadata', 'enabled']) if (updates[key] !== undefined) template[key] = updates[key]
          if (updates.template !== undefined) template.resourceTemplate = updates.template
          if (updates.callback !== undefined) template.readCallback = updates.callback
          this.sendResourceListChanged()
        }
      }
      this._registeredResourceTemplates[name] = template
      const variables = target.uriTemplate.variableNames
      if (Array.isArray(variables) && variables.some(v => !!target.completeCallback(v))) this._completionHandler()
      this._resourceHandlers()
      this.sendResourceListChanged()
      return template
    }

    /** `resource(name, uriOrTemplate, [metadata], readCallback)`, as in SDK 1.x. */
    resource (name, target, ...rest) {
      const metadata = typeof rest[0] === 'object' ? rest.shift() : undefined
      return this._createResource(name, undefined, target, metadata, rest[0])
    }

    registerResource (name, target, config, readCallback) {
      config = config || {}
      let metadata = config
      if (v2) {
        // SDK 2.x keeps these two to itself; the rest is what the resource is listed with.
        const { cacheHint, scopeChallenge, ...listed } = config
        metadata = listed
      }
      return this._createResource(name, config.title, target, metadata, readCallback)
    }

    // -- prompts --------------------------------------------------------------------
    _promptHandlers () {
      if (!this._once('prompts', ['prompts/list', 'prompts/get'], { prompts: { listChanged: true } })) return
      this.server.setRequestHandler('prompts/list', () => ({
        prompts: Object.entries(this._registeredPrompts).filter(([, prompt]) => prompt.enabled).map(([name, prompt]) => ({
          name,
          title: prompt.title,
          description: prompt.description,
          arguments: prompt._args ? prompt._args.arguments() : undefined,
          icons: prompt.icons,
          _meta: prompt._meta
        }))
      }))
      this.server.setRequestHandler('prompts/get', async (request, extra) => {
        const name = request.params.name
        const prompt = this._registeredPrompts[name]
        if (!prompt) throw invalid(`Prompt ${name} not found`)
        if (!prompt.enabled) throw invalid(`Prompt ${name} disabled`)
        if (!prompt._args) return prompt.callback(extra)
        const args = await prompt._args.parse(request.params.arguments === undefined ? {} : request.params.arguments).catch(error => {
          throw invalid(`Invalid arguments for prompt ${name}: ${error.message}`)
        })
        return prompt.callback(args, extra)
      })
    }

    _createPrompt (name, config, callback) {
      if (this._registeredPrompts[name]) throw new Error(`Prompt ${name} is already registered`)
      const argsFor = given => given === undefined ? undefined : schemaOf(given, `prompt ${name}`, 'input', v2)
      const prompt = {
        title: config.title,
        description: config.description,
        argsSchema: config.argsSchema,
        icons: v2 ? config.icons : undefined,
        _meta: v2 ? config._meta : undefined,
        callback,
        enabled: true,
        _args: argsFor(config.argsSchema),
        disable: () => prompt.update({ enabled: false }),
        enable: () => prompt.update({ enabled: true }),
        remove: () => prompt.update({ name: null }),
        update: (updates) => {
          if (updates.name !== undefined && updates.name !== name) {
            delete this._registeredPrompts[name]
            if (updates.name) this._registeredPrompts[updates.name] = prompt
            name = updates.name
          }
          for (const key of ['title', 'description', 'enabled']) if (updates[key] !== undefined) prompt[key] = updates[key]
          if (updates.argsSchema !== undefined) {
            prompt.argsSchema = updates.argsSchema
            prompt._args = argsFor(updates.argsSchema)
          }
          if (updates.callback !== undefined) prompt.callback = updates.callback
          this.sendPromptListChanged()
        }
      }
      this._registeredPrompts[name] = prompt
      const shape = prompt._args && prompt._args.shape
      if (shape && Object.values(shape).some(field => completerOf(unwrapOptional(field)))) this._completionHandler()
      this._promptHandlers()
      this.sendPromptListChanged()
      return prompt
    }

    /** `prompt(name, [description], [argsSchema], cb)`, as in SDK 1.x. */
    prompt (name, ...rest) {
      const config = {}
      if (typeof rest[0] === 'string') config.description = rest.shift()
      if (rest.length > 1) config.argsSchema = rest.shift()
      return this._createPrompt(name, config, rest[0])
    }

    registerPrompt (name, config, cb) {
      return this._createPrompt(name, config || {}, cb)
    }

    // -- notifications --------------------------------------------------------------
    async sendLoggingMessage (params) { return this.server.sendLoggingMessage(params) }
    sendResourceListChanged () { if (this.isConnected()) this.server.sendResourceListChanged().catch(() => {}) }
    sendToolListChanged () { if (this.isConnected()) this.server.sendToolListChanged().catch(() => {}) }
    sendPromptListChanged () { if (this.isConnected()) this.server.sendPromptListChanged().catch(() => {}) }
  }
}

const McpServer = defineMcpServer(false)
const McpServerV2 = defineMcpServer(true)

class ServerV2 extends Server {
  constructor (serverInfo, options) {
    super(serverInfo, options)
    this._v2 = true
  }

  // SDK 2.x, for a `tools/call` handler set by hand: the result as the SDK
  // writes it for revisions before 2026-07-28. Structured content that is not
  // an object also goes out as text and is wrapped in `{ result }`.
  projectCallToolResult (result, outputSchema) {
    const structured = result.structuredContent
    if (structured === undefined) return result
    const bare = typeof structured !== 'object' || structured === null || Array.isArray(structured)
    if (bare && !(result.content || []).some(block => block.type === 'text')) {
      result = { ...result, content: [...(result.content || []), { type: 'text', text: JSON.stringify(structured) }] }
    }
    // 2026-07-28 carries any value as it is; only the text is added.
    const ctx = storage && storage.getStore()
    if (bare && ctx && ctx.perRequestMeta !== null) return result
    return bare || (outputSchema !== undefined && outputSchema.type !== 'object') ? { ...result, structuredContent: { result: structured } } : result
  }
}

/**
 * SDK 2.x: `serveStdio(() => server, { onerror })` or `serveStdio(server)`.
 * As in the SDK the handle comes back at once (`handle.close()`); awaiting it
 * gives `{ server, transport, close }` once the transport runs. The factory is
 * called once, with `{ era: 'legacy' }`: one server answers every revision here.
 */
function serveStdio (target, options = {}) {
  const transport = new StdioServerTransport()
  const started = (async () => {
    const server = typeof target === 'function' ? await target({ era: 'legacy' }) : target
    await server.connect(transport)
    return server
  })()
  const close = () => started.then(server => server.close(), () => {})
  const ready = started.then(server => ({ server, transport, close }))
  // A transport that cannot start is reported, not thrown, when the caller gave `onerror`.
  if (typeof options.onerror === 'function') ready.catch(options.onerror)
  return { transport, close, then: (resolve, reject) => ready.then(resolve, reject) }
}

/**
 * SDK 2.x serves HTTP through `createMcpHandler(factory)` and an adapter for
 * the HTTP framework (`toNodeHandler`). The engine listens itself, so a server
 * that only imports them (its stdio mode is what runs) loads, and one that
 * calls them is told what to do instead.
 */
function noHttpHandler (name) {
  return () => {
    throw new Error(`${name}: the tower-mcp engine listens itself. Remove the HTTP framework code and connect with ` +
      '`new NodeStreamableHTTPServerTransport({ port, host, path })`.')
  }
}

// Key of the client's identity in the `_meta` of a 2026-07-28 request.
const CLIENT_INFO_META_KEY = 'io.modelcontextprotocol/clientInfo'

const isInitializeRequest = value => value != null && value.method === 'initialize'

const shared = {
  ...schemas,
  ErrorCode,
  ResourceTemplate,
  UriTemplate,
  StdioServerTransport,
  StreamableHTTPServerTransport,
  completable: core.completable,
  toJsonSchemaCompat: (schema, opts) => (zod = zod || require('./zod.js')).toJsonSchemaCompat(schema, opts),
  isInitializeRequest,
  LATEST_PROTOCOL_VERSION,
  DEFAULT_NEGOTIATED_PROTOCOL_VERSION,
  SUPPORTED_PROTOCOL_VERSIONS,
  JSONRPC_VERSION
}

module.exports = {
  v1: { ...shared, Server, McpServer, McpError },
  v2: {
    ...shared,
    Server: ServerV2,
    McpServer: McpServerV2,
    ProtocolError,
    ProtocolErrorCode,
    ResourceNotFoundError,
    UrlElicitationRequiredError,
    NodeStreamableHTTPServerTransport: StreamableHTTPServerTransport,
    WebStandardStreamableHTTPServerTransport: StreamableHTTPServerTransport,
    serveStdio,
    createMcpHandler: noHttpHandler('createMcpHandler'),
    toNodeHandler: noHttpHandler('toNodeHandler'),
    localhostOriginValidation: noHttpHandler('localhostOriginValidation'),
    createMcpExpressApp: noHttpHandler('createMcpExpressApp'),
    fromJsonSchema: schema => require('./sdk-json-schema.js').fromJsonSchema(schema),
    MissingRequiredClientCapabilityError,
    // Multi-round-trip requests (sdk-mrtr.js).
    inputRequired: mrtr().inputRequired,
    inputResponse: mrtr().inputResponse,
    acceptedContent: mrtr().acceptedContent,
    createRequestStateCodec: mrtr().createRequestStateCodec,
    isInputRequiredResult: mrtr().isInputRequiredResult,
    CLIENT_CAPABILITIES_META_KEY: mrtr().CLIENT_CAPABILITIES_META_KEY,
    CLIENT_INFO_META_KEY
  },
  methodOf
}
