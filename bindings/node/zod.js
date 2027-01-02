'use strict'
// zod support, loaded on first use. zod is an optional peer: this file never
// runs unless a handler was registered with a zod schema or raw shape, and
// then the user already has zod. Behaviour follows the official SDK so a
// ported server lists the same schemas and reports the same errors:
// v4 schemas go through zod's own `toJSONSchema` (draft-7), v3 schemas
// through `zod-to-json-schema` when it is installed, else through the small
// converter below (same options: strict unions, `$ref`-free, input side).

const DRAFT7 = 'http://json-schema.org/draft-07/schema#'

let bases
function load (id) {
  if (!bases) {
    const { createRequire } = require('module')
    const path = require('path')
    bases = [require]
    // The user's zod may not be resolvable from this package's directory
    // (workspaces, links): also look from the entry script and the cwd.
    for (const from of [process.argv[1], path.join(process.cwd(), 'index.js')]) {
      try {
        if (from) bases.push(createRequire(path.resolve(from)))
      } catch {}
    }
  }
  for (const req of bases) {
    try {
      return req(id)
    } catch (e) {
      if (e.code !== 'MODULE_NOT_FOUND' && e.code !== 'ERR_PACKAGE_PATH_NOT_EXPORTED') throw e
    }
  }
  return undefined
}

const cache = {}
function once (key, make) {
  if (!(key in cache)) cache[key] = make()
  return cache[key]
}

// zod 4's functional API (also shipped inside zod >= 3.25 as `zod/v4-mini`).
const mini = () => once('mini', () => load('zod/v4-mini') || load('zod/v4') || (z => z && z.toJSONSchema ? z : undefined)(load('zod')))
// A zod 3 `z`, for `z.object(shape)`.
const v3 = () => once('v3', () => load('zod/v3') || (z => z && z.ZodFirstPartyTypeKind ? z : undefined)(load('zod')))
const toJson3 = () => once('toJson3', () => (load('zod-to-json-schema') || {}).zodToJsonSchema)

const isV4 = schema => !!schema._zod

function isSchema (x) {
  return x !== null && typeof x === 'object' && (x._zod !== undefined || x._def !== undefined)
}

function message (error) {
  if (error && Array.isArray(error.issues) && error.issues.length) {
    return error.issues.map(issue => {
      if (!issue.path || !issue.path.length) return issue.message
      const path = issue.path.reduce((acc, seg, i) => i === 0 ? String(seg) : typeof seg === 'number' ? `${acc}[${seg}]` : `${acc}.${seg}`, '')
      return `${issue.message} at ${path}`
    }).join('\n')
  }
  return error && typeof error.message === 'string' ? error.message : String(error)
}

function shapeOf (schema) {
  const shape = isV4(schema) ? schema._zod.def && schema._zod.def.shape : schema.shape
  return typeof shape === 'function' ? shape() : shape
}

// -- zod 3 to JSON Schema, for when zod-to-json-schema is not installed ------

const PRIMITIVES = { ZodString: 'string', ZodNumber: 'number', ZodBigInt: 'integer', ZodBoolean: 'boolean', ZodNull: 'null' }

function string3 (def) {
  const out = { type: 'string' }
  for (const check of def.checks || []) {
    switch (check.kind) {
      case 'min': out.minLength = Math.max(out.minLength || 0, check.value); break
      case 'max': out.maxLength = out.maxLength === undefined ? check.value : Math.min(out.maxLength, check.value); break
      case 'length': out.minLength = out.maxLength = check.value; break
      case 'email': out.format = 'email'; break
      case 'url': out.format = 'uri'; break
      case 'uuid': out.format = 'uuid'; break
      case 'datetime': out.format = 'date-time'; break
      case 'date': out.format = 'date'; break
      case 'time': out.format = 'time'; break
      case 'duration': out.format = 'duration'; break
      case 'ip': out.format = check.version === 'v6' ? 'ipv6' : 'ipv4'; break
      case 'regex': out.pattern = check.regex.source; break
      default: break
    }
  }
  return out
}

function number3 (def) {
  const out = { type: 'number' }
  for (const check of def.checks || []) {
    switch (check.kind) {
      case 'int': out.type = 'integer'; break
      case 'min': out[check.inclusive ? 'minimum' : 'exclusiveMinimum'] = check.value; break
      case 'max': out[check.inclusive ? 'maximum' : 'exclusiveMaximum'] = check.value; break
      case 'multipleOf': out.multipleOf = check.value; break
      default: break
    }
  }
  return out
}

function object3 (def) {
  const shape = typeof def.shape === 'function' ? def.shape() : def.shape
  const out = { type: 'object', properties: {} }
  const required = []
  for (const name in shape) {
    const field = shape[name]
    if (!field || !field._def) continue
    const json = convert3(field, true)
    if (json === undefined) continue
    out.properties[name] = json
    if (!(typeof field.isOptional === 'function' ? field.isOptional() : field._def.typeName === 'ZodOptional')) required.push(name)
  }
  if (required.length) out.required = required
  const catchall = def.catchall && def.catchall._def
  if (catchall && catchall.typeName !== 'ZodNever') out.additionalProperties = convert3(def.catchall)
  else out.additionalProperties = def.unknownKeys === 'passthrough'
  return out
}

function union3 (options) {
  options = Array.from(options.values ? options.values() : options)
  const plain = options.every(o => PRIMITIVES[o._def.typeName] && !(o._def.checks && o._def.checks.length))
  if (plain) {
    const types = [...new Set(options.map(o => PRIMITIVES[o._def.typeName]))]
    return { type: types.length > 1 ? types : types[0] }
  }
  if (options.every(o => o._def.typeName === 'ZodLiteral' && ['string', 'number', 'boolean'].includes(typeof o._def.value))) {
    const types = [...new Set(options.map(o => typeof o._def.value))]
    return { type: types.length > 1 ? types : types[0], enum: [...new Set(options.map(o => o._def.value))] }
  }
  if (options.every(o => o._def.typeName === 'ZodEnum')) {
    return { type: 'string', enum: [...new Set(options.flatMap(o => o._def.values))] }
  }
  const anyOf = options.map(o => convert3(o)).filter(o => o !== undefined)
  return anyOf.length ? { anyOf } : undefined
}

function convert3 (schema, property) {
  const def = schema._def
  let out
  switch (def.typeName) {
    case 'ZodString': out = string3(def); break
    case 'ZodNumber': out = number3(def); break
    case 'ZodBigInt': out = { type: 'integer', format: 'int64' }; break
    case 'ZodBoolean': out = { type: 'boolean' }; break
    case 'ZodNull': out = { type: 'null' }; break
    case 'ZodDate': out = { type: 'string', format: 'date-time' }; break
    case 'ZodAny':
    case 'ZodUnknown': out = {}; break
    case 'ZodNever':
    case 'ZodUndefined':
    case 'ZodVoid': out = { not: {} }; break
    case 'ZodObject': out = object3(def); break
    case 'ZodArray': {
      out = { type: 'array' }
      if (def.type && def.type._def && def.type._def.typeName !== 'ZodAny') out.items = convert3(def.type)
      if (def.minLength) out.minItems = def.minLength.value
      if (def.maxLength) out.maxItems = def.maxLength.value
      if (def.exactLength) out.minItems = out.maxItems = def.exactLength.value
      break
    }
    case 'ZodSet': out = { type: 'array', uniqueItems: true, items: convert3(def.valueType) }; break
    case 'ZodTuple': {
      out = { type: 'array', minItems: def.items.length, items: def.items.map(item => convert3(item)) }
      if (def.rest) out.additionalItems = convert3(def.rest)
      else out.maxItems = def.items.length
      break
    }
    case 'ZodRecord':
    case 'ZodMap': {
      out = { type: 'object', additionalProperties: convert3(def.valueType) || {} }
      const key = def.keyType && def.keyType._def
      if (key && key.typeName === 'ZodEnum') out.propertyNames = { enum: key.values }
      else if (key && key.typeName === 'ZodString' && key.checks && key.checks.length) {
        const { type, ...rest } = string3(key)
        out.propertyNames = rest
      }
      break
    }
    case 'ZodEnum': out = { type: 'string', enum: Array.from(def.values) }; break
    case 'ZodNativeEnum': {
      const object = def.values
      const values = Object.keys(object).filter(k => typeof object[object[k]] !== 'number').map(k => object[k])
      const types = [...new Set(values.map(v => typeof v))]
      out = { type: types.length === 1 ? (types[0] === 'string' ? 'string' : 'number') : ['string', 'number'], enum: values }
      break
    }
    case 'ZodLiteral': {
      const value = def.value
      if (value === null) out = { type: 'null' }
      else if (typeof value === 'object') out = { type: Array.isArray(value) ? 'array' : 'object' }
      else if (['string', 'number', 'boolean'].includes(typeof value)) out = { type: typeof value, const: value }
      else out = { type: typeof value === 'bigint' ? 'integer' : 'string' }
      break
    }
    case 'ZodUnion':
    case 'ZodDiscriminatedUnion': out = union3(def.options); break
    case 'ZodIntersection': {
      // As zod-to-json-schema: nested intersections flatten, and a member
      // must not forbid the other member's properties.
      const allOf = [convert3(def.left), convert3(def.right)].filter(Boolean).flatMap(member => {
        if (member.allOf && Object.keys(member).length === 1) return member.allOf
        if (member.additionalProperties === false) {
          const { additionalProperties, ...rest } = member
          return [rest]
        }
        return [member]
      })
      out = allOf.length ? { allOf } : undefined
      break
    }
    case 'ZodOptional': {
      // Optional-ness of a property is its absence from `required`.
      const inner = convert3(def.innerType)
      out = property ? inner : inner && { anyOf: [{ not: {} }, inner] }
      break
    }
    case 'ZodNullable': {
      const inner = def.innerType._def
      if (PRIMITIVES[inner.typeName] && inner.typeName !== 'ZodNull' && !(inner.checks && inner.checks.length)) {
        out = { type: [PRIMITIVES[inner.typeName], 'null'] }
      } else {
        const base = convert3(def.innerType)
        out = base && { anyOf: [base, { type: 'null' }] }
      }
      break
    }
    case 'ZodDefault': out = { ...convert3(def.innerType), default: def.defaultValue() }; break
    case 'ZodCatch':
    case 'ZodReadonly':
    case 'ZodPromise': out = convert3(def.innerType || def.type); break
    case 'ZodBranded': out = convert3(def.type); break
    case 'ZodLazy': out = convert3(def.getter()); break
    case 'ZodEffects': out = convert3(def.schema); break
    case 'ZodPipeline': out = convert3(def.in); break
    default: out = {}; break
  }
  if (out !== undefined && def.description) out = { ...out, description: def.description }
  return out
}

// -- the entry point ----------------------------------------------------------

/**
 * Turn a zod object schema or raw shape into what the binding needs:
 * `json` (the JSON Schema to list), `parse(value) -> Promise<parsed>` (rejects
 * with an Error carrying the SDK's message), `shape`, and `arguments()` (the
 * prompt-argument list).
 */
function compile (input, what, io) {
  let schema = input
  let shape
  if (!isSchema(input)) {
    shape = input
    const fields = Object.values(shape)
    const four = fields.every(isV4)
    if (!four && fields.some(isV4)) throw new Error(`${what}: mixed zod versions in one shape`)
    const z = four ? mini() : v3()
    if (z) schema = z.object(shape)
    else if (fields.length && four) throw new Error(`${what}: cannot load zod to convert the schema; install zod next to @tower-mcp/server or pass a JSON Schema`)
    else schema = undefined
  } else {
    shape = shapeOf(schema)
  }

  let json
  if (schema === undefined) {
    // zod 3 fields but no zod module in reach: build the object by hand.
    const properties = {}
    const required = []
    for (const name in shape) {
      properties[name] = convert3(shape[name], true)
      if (!shape[name].isOptional()) required.push(name)
    }
    json = { type: 'object', properties, ...(required.length ? { required } : {}), additionalProperties: false, $schema: DRAFT7 }
  } else if (isV4(schema)) {
    const z = mini()
    if (!z) throw new Error(`${what}: cannot load zod to convert the schema; install zod next to @tower-mcp/server or pass a JSON Schema`)
    json = z.toJSONSchema(schema, { target: 'draft-7', io })
  } else {
    const convert = toJson3()
    json = convert
      ? convert(schema, { strictUnions: true, pipeStrategy: io })
      : { ...convert3(schema), $schema: DRAFT7 }
  }

  let safeParse
  if (schema === undefined) {
    safeParse = async (value) => {
      const data = {}
      const issues = []
      for (const name in shape) {
        const result = await shape[name].safeParseAsync(value == null ? undefined : value[name])
        if (result.success) {
          if (result.data !== undefined) data[name] = result.data
        } else {
          for (const issue of result.error.issues) issues.push({ ...issue, path: [name, ...issue.path] })
        }
      }
      return issues.length ? { success: false, error: { issues } } : { success: true, data }
    }
  } else if (isV4(schema)) {
    const z = mini()
    safeParse = value => z.safeParseAsync(schema, value)
  } else {
    safeParse = value => schema.safeParseAsync(value)
  }

  return {
    json,
    shape,
    parse: async (value) => {
      const result = await safeParse(value)
      if (!result.success) throw new Error(message(result.error))
      return result.data
    },
    arguments: () => Object.entries(shape || {}).map(([name, field]) => {
      const optional = isV4(field)
        ? field._zod.def && field._zod.def.type === 'optional'
        : typeof field.isOptional === 'function' ? field.isOptional() : field._def.typeName === 'ZodOptional'
      const argument = { name, required: !optional }
      if (field.description) argument.description = field.description
      return argument
    })
  }
}

/** The SDK's `toJsonSchemaCompat` (`server/zod-json-schema-compat.js`): any zod 3 or zod 4 schema, same defaults. */
function toJsonSchemaCompat (schema, opts) {
  opts = opts || {}
  const io = opts.pipeStrategy === undefined || opts.pipeStrategy === null ? 'input' : opts.pipeStrategy
  if (isV4(schema)) {
    const z = mini()
    if (!z) throw new Error('toJsonSchemaCompat: cannot load zod to convert the schema; install zod next to @tower-mcp/server')
    const target = opts.target === 'jsonSchema2019-09' || opts.target === 'draft-2020-12' ? 'draft-2020-12' : 'draft-7'
    return z.toJSONSchema(schema, { target, io })
  }
  const convert = toJson3()
  return convert
    ? convert(schema, { strictUnions: opts.strictUnions === undefined || opts.strictUnions === null ? true : opts.strictUnions, pipeStrategy: io })
    : { ...convert3(schema), $schema: DRAFT7 }
}

// The classic zod 4 API: its schemas carry Standard JSON Schema (`~standard.jsonSchema`), those of zod/v4-mini do not.
const classic = () => once('classic', () => load('zod/v4') || (z => z && z.toJSONSchema ? z : undefined)(load('zod')))

module.exports = { compile, convert3, z4: mini, z4classic: classic, toJsonSchemaCompat }
