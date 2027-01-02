'use strict'
// SDK 2.x multi-round-trip requests (`@modelcontextprotocol/server` 2.6.0), for
// the `/v2` porting surface: the authoring helpers (`inputRequired`,
// `inputResponse`, `acceptedContent`, `createRequestStateCodec`) and the SDK's
// "legacy shim". A handler of `tools/call`, `prompts/get` or `resources/read`
// may return `inputRequired({ inputRequests, requestState })`; for a client of
// a revision before 2026-07-28 the SDK then sends the embedded requests itself
// (`elicitation/create`, `sampling/createMessage`, `roots/list`) and calls the
// handler again with the answers, until it returns a result. `fulfill` is
// that loop, with the SDK's limits and failure texts.

const crypto = require('node:crypto')

const CLIENT_CAPABILITIES_META_KEY = 'io.modelcontextprotocol/clientCapabilities'
const INPUT_REQUIRED_METHODS = new Set(['tools/call', 'prompts/get', 'resources/read'])
const DEFAULT_MAX_ROUNDS = 8
const STATE_ONLY_PACING_MS = 250
const INTERNAL_ERROR = -32603
const INVALID_PARAMS = -32602

const isObject = value => typeof value === 'object' && value !== null && !Array.isArray(value)
const isInputRequiredResult = value => isObject(value) && value.resultType === 'input_required'

function coded (code, message, data) {
  const error = new Error(message)
  error.code = code
  if (data !== undefined) error.data = data
  return error
}

// -- authoring helpers ------------------------------------------------------------

const ROOT_KEYS = new Set(['$schema', 'type', 'properties', 'required'])
const ANNOTATIONS = new Set(['$comment', 'deprecated', 'description', 'examples', 'readOnly', 'title', 'writeOnly'])

/** `requestedSchema` on the wire: JSON Schema as given, or converted from a Standard Schema (zod >= 4.2). */
function requestedSchemaOf (schema) {
  const standard = schema && schema['~standard']
  if (!standard) return schema
  if (!standard.jsonSchema) throw new TypeError('Elicitation requestedSchema must implement Standard JSON Schema (zod >= 4.2.0 does)')
  const converted = { type: 'object', ...standard.jsonSchema.input({ target: 'draft-2020-12' }) }
  const pruned = {}
  const unsupported = []
  for (const [key, value] of Object.entries(converted)) {
    if (ROOT_KEYS.has(key)) pruned[key] = value
    else if (!ANNOTATIONS.has(key) && !key.startsWith('x-')) unsupported.push(key)
  }
  if (unsupported.length) {
    throw new TypeError(`Elicitation requestedSchema contains unsupported JSON Schema constraint(s) after Standard Schema conversion: ${unsupported.join(', ')}`)
  }
  return pruned
}

function buildInputRequired (spec) {
  const hasRequests = spec.inputRequests !== undefined && Object.keys(spec.inputRequests).length > 0
  if (!hasRequests && typeof spec.requestState !== 'string') {
    throw new TypeError('inputRequired() requires at least one of inputRequests (with at least one entry) or requestState (spec: every InputRequiredResult MUST include at least one of the two)')
  }
  const result = { resultType: 'input_required' }
  if (spec.inputRequests !== undefined) result.inputRequests = spec.inputRequests
  if (spec.requestState !== undefined) result.requestState = spec.requestState
  return result
}

const inputRequired = Object.assign(buildInputRequired, {
  elicit: params => ({ method: 'elicitation/create', params: { ...params, mode: 'form', requestedSchema: requestedSchemaOf(params.requestedSchema) } }),
  elicitUrl: params => ({ method: 'elicitation/create', params: { ...params, mode: 'url' } }),
  createMessage: params => ({ method: 'sampling/createMessage', params }),
  listRoots: () => ({ method: 'roots/list' })
})

function inputResponse (responses, key) {
  if (!isObject(responses) || !isObject(responses[key])) return { kind: 'missing' }
  const entry = responses[key]
  if (entry.action === 'accept' || entry.action === 'decline' || entry.action === 'cancel') {
    const view = { kind: 'elicit', action: entry.action }
    if (isObject(entry.content)) view.content = entry.content
    return view
  }
  if (Array.isArray(entry.roots)) return { kind: 'roots', roots: entry.roots }
  if (typeof entry.role === 'string' && entry.content !== undefined) return { kind: 'sampling', result: entry }
  return { kind: 'missing' }
}

function acceptedContent (responses, key, schema) {
  const view = inputResponse(responses, key)
  if (view.kind !== 'elicit' || view.action !== 'accept' || view.content === undefined) return undefined
  if (schema === undefined) return view.content
  const outcome = schema['~standard'].validate(view.content)
  if (outcome instanceof Promise) throw new TypeError('acceptedContent(responses, key, schema) requires a synchronously-validating schema')
  return outcome.issues === undefined ? outcome.value : undefined
}

/** The SDK's signed `requestState`: `"v1." b64url({p, exp, b?}) "." b64url(HMAC-SHA256)`. */
function createRequestStateCodec (options) {
  const key = typeof options.key === 'string' ? Buffer.from(options.key, 'utf8') : Buffer.from(Uint8Array.from(options.key))
  if (key.byteLength < 32) throw new RangeError(`createRequestStateCodec: key must be at least 32 bytes (got ${key.byteLength})`)
  const ttlSeconds = options.ttlSeconds === undefined ? 600 : options.ttlSeconds
  if (!Number.isFinite(ttlSeconds)) throw new RangeError('createRequestStateCodec: ttlSeconds must be a finite number')
  const bind = options.bind
  const mac = text => crypto.createHmac('sha256', key).update(text, 'utf8').digest()
  const bindTag = value => mac('mcp.requestState.bind:' + value).subarray(0, 16).toString('base64url')
  return {
    async mint (payload, ctx) {
      const envelope = { p: payload, exp: Math.floor(Date.now() / 1000) + ttlSeconds }
      if (bind !== undefined) {
        if (ctx === undefined) throw new TypeError('createRequestStateCodec: mint() requires ctx when a bind callback is configured')
        envelope.b = bindTag(bind(ctx))
      }
      const body = Buffer.from(JSON.stringify(envelope), 'utf8').toString('base64url')
      return `v1.${body}.${mac('v1.' + body).toString('base64url')}`
    },
    async verify (state, ctx) {
      const dot = state.lastIndexOf('.')
      if (!state.startsWith('v1.') || dot <= 3) throw new Error('malformed')
      const body = state.slice(3, dot)
      const given = Buffer.from(state.slice(dot + 1), 'base64url')
      const expected = mac('v1.' + body)
      if (given.length !== expected.length || !crypto.timingSafeEqual(given, expected)) throw new Error('mac')
      let envelope
      try {
        envelope = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(Buffer.from(body, 'base64url')))
      } catch {
        throw new Error('malformed')
      }
      if (typeof envelope.exp !== 'number' || envelope.exp < Math.floor(Date.now() / 1000)) throw new Error('expired')
      if (bind !== undefined) {
        const tag = Buffer.from(bindTag(bind(ctx)))
        const got = Buffer.from(String(envelope.b === undefined ? '' : envelope.b))
        if (got.length !== tag.length || !crypto.timingSafeEqual(got, tag)) throw new Error('bind')
      } else if (envelope.b !== undefined) {
        throw new Error('bind')
      }
      return envelope.p
    }
  }
}

// -- the legacy shim ----------------------------------------------------------------

function requiredCapabilities (embedded) {
  switch (embedded.method) {
    case 'elicitation/create': return { elicitation: embedded.params && embedded.params.mode === 'url' ? { url: {} } : { form: {} } }
    case 'sampling/createMessage': {
      const params = embedded.params
      return { sampling: params !== undefined && (params.tools !== undefined || params.toolChoice !== undefined) ? { tools: {} } : {} }
    }
    case 'roots/list': return { roots: {} }
    default: return undefined
  }
}

function declares (required, declared) {
  for (const [capability, members] of Object.entries(required)) {
    const have = declared == null ? undefined : declared[capability]
    if (have === undefined) return false
    for (const member of Object.keys(members)) {
      // A bare `elicitation: {}` is the declaration of form mode from before the modes.
      const implied = capability === 'elicitation' && member === 'form' && isObject(have) && Object.keys(have).length === 0
      if (isObject(have) && have[member] === undefined && !implied) return false
    }
  }
  return true
}

/** tools/call fails as an `isError` result, the other two as a JSON-RPC error. */
function failure (method, message) {
  if (method === 'tools/call') return { content: [{ type: 'text', text: message }], isError: true }
  throw coded(INTERNAL_ERROR, message)
}

function pause (ms, signal) {
  return new Promise((resolve, reject) => {
    if (signal && signal.aborted) return reject(signal.reason)
    const timer = setTimeout(resolve, ms)
    if (signal) signal.addEventListener('abort', () => { clearTimeout(timer); reject(signal.reason) }, { once: true })
  })
}

/**
 * Sends what `first` (an input-required result of `handler`) asks for and
 * calls `handler(request, ctx)` again, until it returns a result.
 * `host` is the SDK-shaped server: `createMessage`, `elicitInput`,
 * `listRoots`, `getClientCapabilities`, the `requestState.verify` and
 * `inputRequired` options, and `nextRequestId()`, the id the SDK would give
 * the next request to the client (it is that request's progress token).
 */
async function fulfill (host, method, handler, request, ctx, first) {
  const options = host.options.inputRequired || {}
  const maxRounds = options.maxRounds === undefined ? DEFAULT_MAX_ROUNDS : options.maxRounds
  const signal = ctx.mcpReq.signal
  let current = first
  for (let round = 1; ; round++) {
    if (round > maxRounds) {
      return failure(method, `Multi-round-trip request '${method}' still required input after ${maxRounds} rounds (inputRequired.maxRounds)`)
    }
    const inputRequests = current.inputRequests
    const hasRequests = inputRequests != null && Object.keys(inputRequests).length > 0
    const requestState = typeof current.requestState === 'string' ? current.requestState : undefined
    if (!hasRequests && requestState === undefined) {
      throw coded(INTERNAL_ERROR, `Handler for ${method} returned an input-required result with neither inputRequests nor requestState (every InputRequiredResult must include at least one of the two)`)
    }
    let responses
    if (hasRequests) {
      const declared = host.getClientCapabilities()
      const legs = []
      for (const [key, entry] of Object.entries(inputRequests)) {
        if (entry === null || typeof entry !== 'object' || typeof entry.method !== 'string') {
          throw coded(INTERNAL_ERROR, `Handler for ${method} returned an invalid input request '${key}': each inputRequests entry must be an embedded elicitation/create, sampling/createMessage, or roots/list request`)
        }
        const required = requiredCapabilities(entry)
        if (required === undefined) {
          throw coded(INTERNAL_ERROR, `Handler for ${method} returned an input request '${key}' of kind '${entry.method}', which is not an embedded request the 2026-07-28 revision defines`)
        }
        if (entry.method !== 'roots/list' && entry.params === undefined) {
          throw coded(INTERNAL_ERROR, `Handler for ${method} returned an input request '${key}' of kind '${entry.method}' without params`)
        }
        if (!declares(required, declared)) {
          return failure(method, `Cannot request input '${key}' (${entry.method}): the client on this 2025-era connection did not declare the required capability${declared === undefined ? ' (no client capabilities are available on this connection — per-request legacy serving cannot receive server-to-client requests)' : ''}`)
        }
        legs.push([key, entry])
      }
      try {
        responses = Object.fromEntries(await Promise.all(legs.map(async ([key, entry]) => {
          // The SDK sends each leg with a progress handler, so the request carries a token: its own id.
          const params = { ...entry.params, _meta: { ...(entry.params && entry.params._meta), progressToken: host.nextRequestId() } }
          if (entry.method === 'elicitation/create') {
            if (params.mode === 'url' && params.elicitationId === undefined) params.elicitationId = crypto.randomUUID()
            return [key, await host.elicitInput(params)]
          }
          if (entry.method === 'sampling/createMessage') return [key, await host.createMessage(params)]
          return [key, await host.listRoots(params)]
        })))
      } catch (error) {
        if (signal && signal.aborted) throw error
        return failure(method, `Fulfilling input required by '${method}' failed: ${error instanceof Error ? error.message : String(error)}`)
      }
    } else {
      await pause(STATE_ONLY_PACING_MS, signal)
    }
    let state = requestState
    const verify = host.options.requestState && host.options.requestState.verify
    const next = { ...ctx, mcpReq: { ...ctx.mcpReq, inputResponses: responses, droppedInputResponseKeys: undefined, requestState: () => state } }
    if (requestState !== undefined && verify) {
      let decoded
      try {
        decoded = await verify(requestState, next)
      } catch (error) {
        if (host.onerror) host.onerror(new Error(`requestState verification rejected ${method}: ${error instanceof Error ? error.message : String(error)}`))
        throw coded(INVALID_PARAMS, 'Invalid or expired requestState', { reason: 'invalid_request_state' })
      }
      if (decoded !== undefined) state = decoded
    }
    const result = await handler(request, next)
    if (!isInputRequiredResult(result)) return result
    current = result
  }
}

module.exports = {
  CLIENT_CAPABILITIES_META_KEY,
  INPUT_REQUIRED_METHODS,
  inputRequired,
  inputResponse,
  acceptedContent,
  createRequestStateCodec,
  isInputRequiredResult,
  fulfill
}
