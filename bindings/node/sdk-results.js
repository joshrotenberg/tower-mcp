'use strict'
// What the official TypeScript SDK does to a `tools/call` result before it
// is sent (SDK 1.24 and later, and 2.x): the result is parsed with the SDK's
// `CallToolResultSchema`. A result that does not fit is the JSON-RPC error
// -32602 "Invalid tools/call result: ..."; one that fits goes out as parsed:
// `content` defaults to `[]` and members a content block does not have are
// dropped. No other result is looked at: lists, `resources/read` and
// `prompts/get` are sent as the handler returned them, whatever is in them.
//
// `callToolResult` does the same without zod, which this package does not
// require. Only the text of the error comes from zod when it can be loaded,
// so that it reads as the SDK's.

const FAIL = Symbol('invalid')

// Where and why the last check failed: `[path, problem]`.
let failure

function fail (path, problem) {
  if (!failure) failure = [path, problem]
  return FAIL
}

const typeOf = value => value === null ? 'null' : Array.isArray(value) ? 'array' : typeof value
const isObject = value => typeof value === 'object' && value !== null && !Array.isArray(value)

function isRecord (value) {
  if (!isObject(value)) return false
  const proto = Object.getPrototypeOf(value)
  return proto === Object.prototype || proto === null
}

/** `value` without the keys that are not in `known`; `value` itself when it has none. */
function strip (value, known) {
  let out
  for (const key in value) {
    if (known.has(key)) continue
    if (!out) {
      out = {}
      for (const kept in value) if (known.has(kept)) out[kept] = value[kept]
    }
  }
  return out || value
}

const optional = (value, type, path) =>
  value === undefined || typeof value === type ? value : fail(path, `expected ${type}, received ${typeOf(value)}`)

const required = (value, type, path) =>
  typeof value === type ? value : fail(path, `expected ${type}, received ${typeOf(value)}`)

function record (value, path) {
  return value === undefined || isRecord(value) ? value : fail(path, `expected record, received ${typeOf(value)}`)
}

function base64 (value, path) {
  if (typeof value !== 'string') return fail(path, `expected string, received ${typeOf(value)}`)
  try {
    atob(value)
    return value
  } catch {
    return fail(path, 'Invalid Base64 string')
  }
}

const DATETIME = /^\d{4}-(0[1-9]|1[0-2])-(0[1-9]|[12]\d|3[01])T([01]\d|2[0-3]):[0-5]\d(:[0-5]\d(\.\d+)?)?(Z|[+-]([01]\d|2[0-3]):[0-5]\d)$/
const ANNOTATIONS = new Set(['audience', 'priority', 'lastModified'])

function annotations (value, path) {
  if (value === undefined) return value
  if (!isObject(value)) return fail(path, `expected object, received ${typeOf(value)}`)
  const { audience, priority, lastModified } = value
  if (audience !== undefined) {
    if (!Array.isArray(audience)) return fail(`${path}.audience`, `expected array, received ${typeOf(audience)}`)
    if (!audience.every(role => role === 'user' || role === 'assistant')) return fail(`${path}.audience`, 'expected one of "user"|"assistant"')
  }
  if (priority !== undefined && !(typeof priority === 'number' && priority >= 0 && priority <= 1)) {
    return fail(`${path}.priority`, 'expected a number between 0 and 1')
  }
  if (lastModified !== undefined && !(typeof lastModified === 'string' && DATETIME.test(lastModified))) {
    return fail(`${path}.lastModified`, 'Invalid ISO datetime')
  }
  return strip(value, ANNOTATIONS)
}

/** A copy of `value` with `changes` over it when any of them differs, else `value`. */
function withChanges (value, known, changes) {
  let out = strip(value, known)
  for (const key in changes) {
    if (changes[key] === value[key]) continue
    if (out === value) out = { ...value }
    out[key] = changes[key]
  }
  return out
}

const TEXT = new Set(['type', 'text', 'annotations', '_meta'])
const MEDIA = new Set(['type', 'data', 'mimeType', 'annotations', '_meta'])
const EMBEDDED = new Set(['type', 'resource', 'annotations', '_meta'])
const TEXT_CONTENTS = new Set(['uri', 'mimeType', '_meta', 'text'])
const BLOB_CONTENTS = new Set(['uri', 'mimeType', '_meta', 'blob'])
const LINK = new Set(['type', 'name', 'title', 'icons', 'uri', 'description', 'mimeType', 'size', 'annotations', '_meta'])
const ICON = new Set(['src', 'mimeType', 'sizes', 'theme'])

function icons (value, path) {
  if (value === undefined) return value
  if (!Array.isArray(value)) return fail(path, `expected array, received ${typeOf(value)}`)
  let out = value
  for (let i = 0; i < value.length; i++) {
    const icon = value[i]
    const at = `${path}[${i}]`
    if (!isObject(icon)) return fail(at, `expected object, received ${typeOf(icon)}`)
    if (required(icon.src, 'string', `${at}.src`) === FAIL || optional(icon.mimeType, 'string', `${at}.mimeType`) === FAIL) return FAIL
    if (icon.sizes !== undefined && !(Array.isArray(icon.sizes) && icon.sizes.every(size => typeof size === 'string'))) {
      return fail(`${at}.sizes`, 'expected an array of strings')
    }
    if (icon.theme !== undefined && icon.theme !== 'light' && icon.theme !== 'dark') return fail(`${at}.theme`, 'expected one of "light"|"dark"')
    const kept = strip(icon, ICON)
    if (kept !== icon) {
      if (out === value) out = value.slice()
      out[i] = kept
    }
  }
  return out
}

function contents (value, path) {
  if (!isObject(value)) return fail(path, `expected object, received ${typeOf(value)}`)
  if (required(value.uri, 'string', `${path}.uri`) === FAIL || optional(value.mimeType, 'string', `${path}.mimeType`) === FAIL ||
      record(value._meta, `${path}._meta`) === FAIL) return FAIL
  // A union: text contents first, then blob contents.
  if (typeof value.text === 'string') return strip(value, TEXT_CONTENTS)
  const kept = failure
  if (base64(value.blob, `${path}.blob`) === FAIL) {
    failure = kept
    return fail(path, 'expected text contents or blob contents')
  }
  return strip(value, BLOB_CONTENTS)
}

function block (value, path) {
  if (!isObject(value)) return fail(path, `expected object, received ${typeOf(value)}`)
  switch (value.type) {
    case 'text': {
      if (required(value.text, 'string', `${path}.text`) === FAIL) return FAIL
      // The common block has nothing else to look at.
      if (value.annotations === undefined && value._meta === undefined) return strip(value, TEXT)
      const changes = { annotations: annotations(value.annotations, `${path}.annotations`), _meta: record(value._meta, `${path}._meta`) }
      return changes.annotations === FAIL || changes._meta === FAIL ? FAIL : withChanges(value, TEXT, changes)
    }
    case 'image':
    case 'audio': {
      if (base64(value.data, `${path}.data`) === FAIL || required(value.mimeType, 'string', `${path}.mimeType`) === FAIL) return FAIL
      const changes = { annotations: annotations(value.annotations, `${path}.annotations`), _meta: record(value._meta, `${path}._meta`) }
      return changes.annotations === FAIL || changes._meta === FAIL ? FAIL : withChanges(value, MEDIA, changes)
    }
    case 'resource': {
      const changes = {
        resource: contents(value.resource, `${path}.resource`),
        annotations: annotations(value.annotations, `${path}.annotations`),
        _meta: record(value._meta, `${path}._meta`)
      }
      return changes.resource === FAIL || changes.annotations === FAIL || changes._meta === FAIL ? FAIL : withChanges(value, EMBEDDED, changes)
    }
    case 'resource_link': {
      if (required(value.name, 'string', `${path}.name`) === FAIL || optional(value.title, 'string', `${path}.title`) === FAIL ||
          required(value.uri, 'string', `${path}.uri`) === FAIL || optional(value.description, 'string', `${path}.description`) === FAIL ||
          optional(value.mimeType, 'string', `${path}.mimeType`) === FAIL) return FAIL
      if (value.size !== undefined && !(typeof value.size === 'number' && Number.isFinite(value.size))) return fail(`${path}.size`, 'expected number')
      if (value._meta !== undefined && !isObject(value._meta)) return fail(`${path}._meta`, `expected object, received ${typeOf(value._meta)}`)
      const changes = { icons: icons(value.icons, `${path}.icons`), annotations: annotations(value.annotations, `${path}.annotations`) }
      return changes.icons === FAIL || changes.annotations === FAIL ? FAIL : withChanges(value, LINK, changes)
    }
    default:
      return fail(`${path}.type`, 'expected one of "text"|"image"|"audio"|"resource_link"|"resource"')
  }
}

const RELATED_TASK = 'io.modelcontextprotocol/related-task'

function resultMeta (value) {
  if (value === undefined) return value
  if (!isObject(value)) return fail('_meta', `expected object, received ${typeOf(value)}`)
  const token = value.progressToken
  if (token !== undefined && typeof token !== 'string' && !Number.isInteger(token)) return fail('_meta.progressToken', 'expected string or integer')
  const task = value[RELATED_TASK]
  if (task === undefined) return value
  if (!isObject(task)) return fail(`_meta.${RELATED_TASK}`, `expected object, received ${typeOf(task)}`)
  if (required(task.taskId, 'string', `_meta.${RELATED_TASK}.taskId`) === FAIL) return FAIL
  return Object.keys(task).length === 1 ? value : { ...value, [RELATED_TASK]: { taskId: task.taskId } }
}

/**
 * The result as the SDK's schema parses it, or `FAIL`. `anyStructured`: the
 * request is of revision 2026-07-28, where `structuredContent` is any value.
 */
function parse (result, anyStructured) {
  failure = undefined
  if (!isObject(result)) return fail('', `expected object, received ${typeOf(result)}`)
  const meta = resultMeta(result._meta)
  if (meta === FAIL) return FAIL
  const given = result.content
  let content = given
  if (!Array.isArray(given)) return fail('content', `expected array, received ${typeOf(given)}`)
  for (let i = 0; i < given.length; i++) {
    const parsed = block(given[i], `content[${i}]`)
    if (parsed === FAIL) return FAIL
    if (parsed !== given[i]) {
      if (content === given) content = given.slice()
      content[i] = parsed
    }
  }
  if (!anyStructured && record(result.structuredContent, 'structuredContent') === FAIL) return FAIL
  if (optional(result.isError, 'boolean', 'isError') === FAIL) return FAIL
  if (content === given && meta === result._meta) return result
  const out = { ...result, content }
  if (meta !== result._meta) out._meta = meta
  return out
}

// -- the SDK's own wording -----------------------------------------------------

let schemas
/** The SDK's schema, built with the zod the server has, or null without zod 4. */
function sdkSchemas () {
  if (schemas !== undefined) return schemas
  schemas = null
  try {
    const z = require('./zod.js').z4classic()
    if (!z || !z.looseObject || !z.iso) return schemas
    const meta = z.record(z.string(), z.unknown()).optional()
    const base64 = z.string().refine(value => {
      try {
        atob(value)
        return true
      } catch {
        return false
      }
    }, { message: 'Invalid Base64 string' })
    const annotations = z.object({
      audience: z.array(z.enum(['user', 'assistant'])).optional(),
      priority: z.number().min(0).max(1).optional(),
      lastModified: z.iso.datetime({ offset: true }).optional()
    }).optional()
    const contents = { uri: z.string(), mimeType: z.optional(z.string()), _meta: meta }
    const icon = z.object({
      src: z.string(),
      mimeType: z.string().optional(),
      sizes: z.array(z.string()).optional(),
      theme: z.enum(['light', 'dark']).optional()
    })
    const block = z.union([
      z.object({ type: z.literal('text'), text: z.string(), annotations, _meta: meta }),
      z.object({ type: z.literal('image'), data: base64, mimeType: z.string(), annotations, _meta: meta }),
      z.object({ type: z.literal('audio'), data: base64, mimeType: z.string(), annotations, _meta: meta }),
      z.object({
        name: z.string(),
        title: z.string().optional(),
        icons: z.array(icon).optional(),
        uri: z.string(),
        description: z.optional(z.string()),
        mimeType: z.optional(z.string()),
        size: z.optional(z.number()),
        annotations,
        _meta: z.optional(z.looseObject({})),
        type: z.literal('resource_link')
      }),
      z.object({
        type: z.literal('resource'),
        resource: z.union([z.object({ ...contents, text: z.string() }), z.object({ ...contents, blob: base64 })]),
        annotations,
        _meta: meta
      })
    ])
    const resultMeta = z.looseObject({
      progressToken: z.union([z.string(), z.number().int()]).optional(),
      [RELATED_TASK]: z.object({ taskId: z.string() }).optional()
    }).optional()
    const result = structured => z.looseObject({
      _meta: resultMeta,
      content: z.array(block),
      structuredContent: structured,
      isError: z.boolean().optional()
    })
    schemas = [result(z.record(z.string(), z.unknown()).optional()), result(z.unknown().optional())]
  } catch {
    schemas = null
  }
  return schemas
}

/**
 * A `tools/call` result as the SDK sends it. Throws an `Error` whose message
 * is the SDK's "Invalid tools/call result: ..." when the SDK would refuse it.
 * `v2`: SDK 2.x, which gives a result without `content` an empty one only
 * when it is not a result of another family.
 */
function callToolResult (result, v2, anyStructured) {
  if (isObject(result) && result.content === undefined &&
      !(v2 && ('task' in result || 'inputRequests' in result || 'requestState' in result))) {
    result = { ...result, content: [] }
  }
  const parsed = parse(result, anyStructured)
  if (parsed !== FAIL) return parsed
  let message = failure[0] ? `${failure[0]}: ${failure[1]}` : failure[1]
  const sdk = sdkSchemas()
  if (sdk) {
    const outcome = sdk[anyStructured ? 1 : 0].safeParse(result)
    // The schema has the last word where the two disagree.
    if (outcome.success) return outcome.data
    message = outcome.error.message
  }
  throw new Error(`Invalid tools/call result: ${message}`)
}

module.exports = { callToolResult }
