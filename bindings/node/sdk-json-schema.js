'use strict'
// SDK 2.x `fromJsonSchema(schema)`: a plain JSON Schema as the Standard Schema
// that `registerTool` takes. The SDK validates with a bundled Ajv; this is a
// small validator of the keywords tool schemas are written with. It stops at
// the first failure and words it as Ajv does (`data/path must ...`). A schema
// with a keyword it would have to ignore is refused when it is wrapped, so
// nothing passes unchecked. `format` is an annotation here.

const UNSUPPORTED = ['$ref', '$dynamicRef', 'patternProperties', 'propertyNames', 'if', 'then', 'else',
  'dependentRequired', 'dependentSchemas', 'contains', 'minContains', 'maxContains', 'unevaluatedProperties', 'unevaluatedItems']

const typeOf = value => value === null
  ? 'null'
  : Array.isArray(value) ? 'array' : typeof value === 'number' && Number.isInteger(value) ? 'integer' : typeof value

const isType = (value, type) => {
  const actual = typeOf(value)
  return actual === type || (type === 'number' && actual === 'integer')
}

function equal (a, b) {
  if (a === b) return true
  if (typeof a !== 'object' || typeof b !== 'object' || a === null || b === null) return false
  if (Array.isArray(a) !== Array.isArray(b)) return false
  const keys = Object.keys(a)
  return keys.length === Object.keys(b).length && keys.every(key => equal(a[key], b[key]))
}

function supported (schema, at) {
  if (typeof schema !== 'object' || schema === null) return
  for (const keyword of UNSUPPORTED) {
    if (keyword in schema) throw new Error(`fromJsonSchema: the keyword "${keyword}" (at ${at || '#'}) is not supported by @tower-mcp/server; pass a zod schema instead`)
  }
  for (const key of ['properties', '$defs', 'definitions']) {
    for (const [name, sub] of Object.entries(schema[key] || {})) supported(sub, `${at}/${key}/${name}`)
  }
  for (const key of ['items', 'additionalProperties', 'not']) supported(schema[key], `${at}/${key}`)
  for (const key of ['anyOf', 'oneOf', 'allOf', 'prefixItems']) (schema[key] || []).forEach((sub, i) => supported(sub, `${at}/${key}/${i}`))
}

/** The first failure of `value` against `schema`, in Ajv's words, or undefined. */
function check (schema, value, path) {
  if (schema === true || schema === undefined) return undefined
  if (schema === false) return `${path} boolean schema is false`
  if (schema.type !== undefined) {
    const types = Array.isArray(schema.type) ? schema.type : [schema.type]
    if (!types.some(type => isType(value, type))) return `${path} must be ${types.join(',')}`
  }
  if ('const' in schema && !equal(value, schema.const)) return `${path} must be equal to constant`
  if (schema.enum && !schema.enum.some(option => equal(value, option))) return `${path} must be equal to one of the allowed values`
  if (typeof value === 'number') {
    if (schema.minimum !== undefined && value < schema.minimum) return `${path} must be >= ${schema.minimum}`
    if (schema.maximum !== undefined && value > schema.maximum) return `${path} must be <= ${schema.maximum}`
    if (schema.exclusiveMinimum !== undefined && value <= schema.exclusiveMinimum) return `${path} must be > ${schema.exclusiveMinimum}`
    if (schema.exclusiveMaximum !== undefined && value >= schema.exclusiveMaximum) return `${path} must be < ${schema.exclusiveMaximum}`
    if (schema.multipleOf !== undefined && !Number.isInteger(value / schema.multipleOf)) return `${path} must be multiple of ${schema.multipleOf}`
  }
  if (typeof value === 'string') {
    const length = [...value].length
    if (schema.minLength !== undefined && length < schema.minLength) return `${path} must NOT have fewer than ${schema.minLength} characters`
    if (schema.maxLength !== undefined && length > schema.maxLength) return `${path} must NOT have more than ${schema.maxLength} characters`
    if (schema.pattern !== undefined && !new RegExp(schema.pattern, 'u').test(value)) return `${path} must match pattern "${schema.pattern}"`
  }
  if (Array.isArray(value)) {
    if (schema.minItems !== undefined && value.length < schema.minItems) return `${path} must NOT have fewer than ${schema.minItems} items`
    if (schema.maxItems !== undefined && value.length > schema.maxItems) return `${path} must NOT have more than ${schema.maxItems} items`
    if (schema.uniqueItems) {
      for (let i = 1; i < value.length; i++) {
        const j = value.findIndex((other, at) => at < i && equal(other, value[i]))
        if (j >= 0) return `${path} must NOT have duplicate items (items ## ${j} and ${i} are identical)`
      }
    }
    const prefix = schema.prefixItems || []
    for (let i = 0; i < value.length; i++) {
      const failure = check(i < prefix.length ? prefix[i] : schema.items, value[i], `${path}/${i}`)
      if (failure) return failure
    }
  }
  if (typeOf(value) === 'object') {
    const keys = Object.keys(value)
    if (schema.minProperties !== undefined && keys.length < schema.minProperties) return `${path} must NOT have fewer than ${schema.minProperties} properties`
    if (schema.maxProperties !== undefined && keys.length > schema.maxProperties) return `${path} must NOT have more than ${schema.maxProperties} properties`
    for (const name of schema.required || []) {
      if (!Object.prototype.hasOwnProperty.call(value, name)) return `${path} must have required property '${name}'`
    }
    const properties = schema.properties || {}
    for (const key of keys) {
      if (Object.prototype.hasOwnProperty.call(properties, key)) {
        const failure = check(properties[key], value[key], `${path}/${key.replace(/~/g, '~0').replace(/\//g, '~1')}`)
        if (failure) return failure
      } else if (schema.additionalProperties === false) {
        return `${path} must NOT have additional properties`
      } else if (typeof schema.additionalProperties === 'object') {
        const failure = check(schema.additionalProperties, value[key], `${path}/${key}`)
        if (failure) return failure
      }
    }
  }
  for (const sub of schema.allOf || []) {
    const failure = check(sub, value, path)
    if (failure) return failure
  }
  if (schema.anyOf) {
    const failures = schema.anyOf.map(sub => check(sub, value, path))
    if (failures.every(Boolean)) return `${failures.join(', ')}, ${path} must match a schema in anyOf`
  }
  if (schema.oneOf) {
    const failures = schema.oneOf.map(sub => check(sub, value, path))
    const passing = failures.filter(failure => !failure).length
    if (passing !== 1) return `${failures.filter(Boolean).concat(`${path} must match exactly one schema in oneOf`).join(', ')}`
  }
  if (schema.not !== undefined && !check(schema.not, value, path)) return `${path} must NOT be valid`
  return undefined
}

function fromJsonSchema (schema) {
  supported(schema, '')
  return {
    '~standard': {
      version: 1,
      vendor: 'mcp',
      jsonSchema: { input: () => schema, output: () => schema },
      validate: (data) => {
        const failure = check(schema, data, 'data')
        return failure ? { issues: [{ message: failure }] } : { value: data }
      }
    }
  }
}

module.exports = { fromJsonSchema }
