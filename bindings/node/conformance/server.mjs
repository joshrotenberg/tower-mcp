// MCP conformance server, written against the public `@tower-mcp/server` API
// only. It mirrors `examples/conformance-server` (the Rust reference) tool for
// tool, resource for resource and prompt for prompt, so the official
// conformance suite can be run through the Node package:
//
//   node server.mjs                  # streamable HTTP on 127.0.0.1:3001/mcp
//   node server.mjs --port 3201
//   node server.mjs --transport stdio
//
// `run.sh` next to this file starts it and runs every suite version.
import { setTimeout as sleep } from 'node:timers/promises'
import {
  Server, McpError, ToolError, InputRequired, elicitRequest, sampleRequest, rootsRequest
} from '../index.mjs'

// 1x1 red PNG.
const RED_PIXEL_PNG = Buffer.from([
  0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
  0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
  0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
  0x00, 0x00, 0x03, 0x00, 0x01, 0x36, 0x28, 0x19, 0x00, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
  0x44, 0xAE, 0x42, 0x60, 0x82
])

// Minimal WAV: 8 kHz, 8-bit, mono, one sample of silence.
const MINIMAL_WAV = Buffer.from([
  0x52, 0x49, 0x46, 0x46, 0x25, 0x00, 0x00, 0x00, 0x57, 0x41, 0x56, 0x45, 0x66, 0x6D, 0x74, 0x20,
  0x10, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x40, 0x1F, 0x00, 0x00, 0x40, 0x1F, 0x00, 0x00,
  0x01, 0x00, 0x08, 0x00, 0x64, 0x61, 0x74, 0x61, 0x01, 0x00, 0x00, 0x00, 0x80
])

const IMAGE = { type: 'image', data: RED_PIXEL_PNG.toString('base64'), mimeType: 'image/png' }
const AUDIO = { type: 'audio', data: MINIMAL_WAV.toString('base64'), mimeType: 'audio/wav' }
const EMBEDDED = {
  type: 'resource',
  resource: { uri: 'test://embedded-resource', mimeType: 'text/plain', text: 'Embedded resource content' }
}

const server = new Server({
  name: 'conformance-server',
  version: '0.1.0',
  instructions:
    'MCP conformance test server implementing all spec features. ' +
    'This server passes all official MCP server conformance checks and ' +
    'demonstrates tools, resources, prompts, progress notifications, ' +
    'logging, sampling, and elicitation.',
  // SEP-2549: a 60-second TTL hint on list and read responses.
  listTtlMs: 60_000,
  readTtlMs: 60_000,
  // SEP-2577: logging is deprecated since the 2026-07-28 protocol.
  loggingDeprecated: {
    since: '2026-07-28',
    message: 'Logging notifications are deprecated; use structured tool output instead.'
  },
  // Signs the requestState of the input-required fixtures.
  requestStateKey: 'tower-mcp-conformance-state-key-2026-07-28',
  requestStateTtlSecs: 300,
  // Skills extension: also serve resources/directory/read.
  skillsDirectoryRead: true
})

// ---------------------------------------------------------------------------
// Tools: content types
// ---------------------------------------------------------------------------

server.tool('test_simple_text', { description: 'Returns simple text content' },
  () => 'This is a simple text response for testing.')

server.tool('test_image_content', { description: 'Returns image content (1x1 red PNG)' }, () => IMAGE)

server.tool('test_audio_content', { description: 'Returns audio content (minimal WAV)' }, () => AUDIO)

server.tool('test_embedded_resource', { description: 'Returns an embedded resource' }, () => EMBEDDED)

server.tool('test_multiple_content_types',
  { description: 'Returns multiple content types (text + image + resource)' },
  () => ['This is text content', IMAGE, EMBEDDED])

server.tool('test_error_handling', { description: 'Returns an error result' }, () => {
  throw new ToolError('This is an error response')
})

// ---------------------------------------------------------------------------
// Tools: logging and progress
// ---------------------------------------------------------------------------

server.tool('test_tool_with_logging', { description: 'Sends log notifications then returns text' },
  async (args, ctx) => {
    ctx.info('Tool execution started', 'conformance')
    await sleep(50)
    ctx.info('Tool processing data', 'conformance')
    await sleep(50)
    ctx.info('Tool execution completed', 'conformance')
    return 'Logging complete'
  })

server.tool('test_tool_with_progress',
  { description: 'Sends progress notifications (0/50/100) then returns text' },
  async (args, ctx) => {
    ctx.progress(0, 100, 'Starting')
    await sleep(50)
    ctx.progress(50, 100, 'Halfway')
    await sleep(50)
    ctx.progress(100, 100, 'Complete')
    // Let the last notification reach the stream before the result does.
    await sleep(100)
    return 'Progress complete'
  })

// ---------------------------------------------------------------------------
// Tools: sampling and elicitation (2025 sessions)
// ---------------------------------------------------------------------------

const promptArg = { type: 'object', properties: { prompt: { type: 'string', default: '' } } }
const messageArg = { type: 'object', properties: { message: { type: 'string', default: '' } } }

// The suite sends `prompt`; like the Rust reference this fixture asks a fixed
// question.
server.tool('test_sampling',
  { description: 'Requests LLM sampling via context and returns the response', inputSchema: promptArg },
  async (args, ctx) => {
    if (!ctx.canSample) throw new ToolError('Sampling not available')
    let result
    try {
      result = await ctx.sample({
        messages: [{ role: 'user', content: { type: 'text', text: 'Test sampling request' } }],
        maxTokens: 100
      })
    } catch (error) {
      throw new ToolError(`Sampling failed: ${error.message}`)
    }
    const first = Array.isArray(result.content) ? result.content[0] : result.content
    if (!first) return 'No content'
    return first.type === 'text' ? first.text : JSON.stringify(first)
  })

async function elicit (ctx, message, requestedSchema) {
  if (!ctx.canElicit) throw new ToolError('Elicitation not available')
  try {
    return await ctx.elicit({ mode: 'form', message, requestedSchema })
  } catch (error) {
    throw new ToolError(`Elicitation failed: ${error.message}`)
  }
}

// The suite sends `message`; like the Rust reference this fixture asks a
// fixed question.
server.tool('test_elicitation',
  { description: 'Requests elicitation via context and returns the response', inputSchema: messageArg },
  async (args, ctx) => {
    const result = await elicit(ctx, 'Please provide test input', {
      type: 'object',
      properties: { test_field: { type: 'string', description: 'A test field' } },
      required: ['test_field']
    })
    return `action=${result.action} content=${JSON.stringify(result.content)}`
  })

server.tool('test_elicitation_sep1034_defaults',
  { description: 'Requests elicitation with default values for all primitive types' },
  async (args, ctx) => {
    const result = await elicit(ctx, 'Please provide details with defaults', {
      type: 'object',
      properties: {
        name: { type: 'string', description: 'Name', default: 'John Doe' },
        age: { type: 'integer', description: 'Age', default: 30 },
        score: { type: 'number', description: 'Score', default: 95.5 },
        status: {
          type: 'string',
          description: 'Status',
          enum: ['active', 'inactive', 'pending'],
          default: 'active'
        },
        verified: { type: 'boolean', description: 'Verified', default: true }
      },
      required: ['name']
    })
    return `Elicitation completed: action=${result.action}, content=${JSON.stringify(result.content)}`
  })

const titled = pairs => pairs.map(([value, title]) => ({ const: value, title }))

const SEP1330_ENUMS = {
  type: 'object',
  properties: {
    // 1. Untitled single-select
    untitledSingle: { type: 'string', enum: ['option1', 'option2', 'option3'] },
    // 2. Titled single-select
    titledSingle: {
      type: 'string',
      oneOf: titled([['value1', 'First Option'], ['value2', 'Second Option'], ['value3', 'Third Option']])
    },
    // 3. Legacy titled (deprecated)
    legacyEnum: {
      type: 'string',
      enum: ['opt1', 'opt2', 'opt3'],
      enumNames: ['Option One', 'Option Two', 'Option Three']
    },
    // 4. Untitled multi-select
    untitledMulti: { type: 'array', items: { type: 'string', enum: ['option1', 'option2', 'option3'] } },
    // 5. Titled multi-select
    titledMulti: {
      type: 'array',
      items: {
        anyOf: titled([['value1', 'First Choice'], ['value2', 'Second Choice'], ['value3', 'Third Choice']])
      }
    }
  }
}

server.tool('test_elicitation_sep1330_enums',
  { description: 'Requests elicitation with enum schemas -- all 5 SEP-1330 variants' },
  async (args, ctx) => {
    const result = await elicit(ctx, 'Please select from enum options', SEP1330_ENUMS)
    return `Elicitation completed: action=${result.action}, content=${JSON.stringify(result.content)}`
  })

// ---------------------------------------------------------------------------
// Tools: 2026-07-28 fixtures
// ---------------------------------------------------------------------------

server.tool('test_per_request_meta', {
  description:
    'Reflects per-request _meta from the request context. ' +
    'Returns protocol_version and client_info.name when a 2026-07-28 ' +
    '_meta block is present, or "no meta" when absent. ' +
    'Exercises SEP-2575 per-request metadata threading (#870).'
}, (args, ctx) => {
  const meta = ctx.perRequestMeta
  if (!meta) return 'no meta'
  const version = meta['io.modelcontextprotocol/protocolVersion'] ?? 'unknown'
  const client = (meta['io.modelcontextprotocol/clientInfo'] || {}).name ?? 'unknown'
  return `protocol_version=${version} client_name=${client}`
})

// A stable-protocol fixture that opts in to task execution: one such tool
// makes the server advertise task support to 2025 clients.
server.tool('test_create_task', {
  description:
    'A tool that supports async task execution (SEP-2663 tasks extension). ' +
    'The server advertises this partial implementation only on the ' +
    'stable protocol path.',
  taskSupport: 'optional'
}, () => 'task support available')

// The suite checks that this schema comes back from tools/list unmodified.
server.tool('json_schema_2020_12_tool', {
  description: 'Tool with JSON Schema 2020-12 features',
  inputSchema: {
    $schema: 'https://json-schema.org/draft/2020-12/schema',
    type: 'object',
    $defs: {
      address: {
        $anchor: 'address',
        type: 'object',
        properties: { street: { type: 'string' }, city: { type: 'string' } }
      }
    },
    properties: { name: { type: 'string' }, address: { $ref: '#/$defs/address' } },
    allOf: [{ anyOf: [{ required: ['name'] }, { required: ['address'] }] }],
    if: { required: ['address'] },
    then: { properties: { address: { required: ['street'] } } },
    else: { required: ['name'] },
    additionalProperties: false
  }
}, ({ name = 'world' }) => `Hello, ${name}!`)

// SEP-2243: `x-mcp-header` promotes `value` to an `Mcp-Param-Value` HTTP
// header, which the engine checks against the body.
server.tool('test_custom_header', {
  description: 'Validates SEP-2243 custom parameter headers',
  inputSchema: {
    type: 'object',
    properties: { value: { type: 'string', 'x-mcp-header': 'Value' } },
    required: ['value']
  }
}, ({ value }) => value)

server.tool('test_missing_capability', {
  description: 'Requires the caller to advertise the sampling capability',
  requiredClientCapabilities: { sampling: {} }
}, () => 'sampling capability present')

server.tool('test_logging_tool',
  { description: 'Emits a log notification when the request authorizes logging' },
  (args, ctx) => {
    ctx.info('Diagnostic log message', 'conformance')
    return 'Logging diagnostic complete'
  })

server.tool('test_streaming_elicitation',
  { description: 'Verifies legacy in-flight elicitation is disabled on final response streams' },
  (args, ctx) => {
    if (ctx.canElicit) throw new ToolError('Legacy independent elicitation must not be available')
    return 'No independent elicitation request emitted'
  })

server.tool('test_trigger_tool_change', { description: 'Emits a tools/list_changed notification' },
  (args, ctx) => {
    if (!ctx.notifyToolsListChanged()) throw new ToolError('Notification channel unavailable')
    return 'Tool change emitted'
  })

server.tool('test_trigger_prompt_change', { description: 'Emits a prompts/list_changed notification' },
  (args, ctx) => {
    if (!ctx.notifyPromptsListChanged()) throw new ToolError('Notification channel unavailable')
    return 'Prompt change emitted'
  })

// ---------------------------------------------------------------------------
// Tools: input-required results (SEP-2322 multi-round-trip requests)
// ---------------------------------------------------------------------------

const ask = (message, field, type = 'string') =>
  elicitRequest(message, { type: 'object', properties: { [field]: { type } }, required: [field] })

/** The verified state of this retry; it must belong to `flow`. */
function stateOf (ctx, flow, rounds = [1]) {
  const state = ctx.decodeState()
  if (state == null) throw new McpError(-32602, 'requestState is required')
  if (state.flow !== flow || !rounds.includes(state.round)) {
    throw new McpError(-32602, 'requestState belongs to another flow')
  }
  return state
}

const answered = (ctx, ...keys) => {
  const responses = ctx.inputResponses || {}
  return keys.every(key => key in responses)
}

server.tool('test_input_required_result_elicitation',
  { mrtr: true, description: 'SEP-2322 elicitation continuation fixture' },
  (args, ctx) => answered(ctx, 'user_name')
    ? 'Hello, Alice!'
    : ctx.inputRequired({ user_name: ask('What is your name?', 'name') }))

server.tool('test_input_required_result_sampling',
  { mrtr: true, description: 'SEP-2322 sampling continuation fixture' },
  async (args, ctx) => answered(ctx, 'capital_question')
    ? 'The capital of France is Paris.'
    : ctx.inputRequired({
      capital_question: sampleRequest('What is the capital of France?', { maxTokens: 100 })
    }))

server.tool('test_input_required_result_list_roots',
  { mrtr: true, description: 'SEP-2322 roots continuation fixture' },
  (args, ctx) => answered(ctx, 'client_roots')
    ? 'Received client roots'
    : ctx.inputRequired({ client_roots: rootsRequest() }))

server.tool('test_input_required_result_request_state',
  { mrtr: true, description: 'SEP-2322 integrity-protected requestState fixture' },
  (args, ctx) => {
    if (answered(ctx, 'confirm')) {
      stateOf(ctx, 'request-state')
      return 'state-ok'
    }
    return ctx.inputRequired({ confirm: ask('Please confirm', 'ok', 'boolean') },
      { flow: 'request-state', round: 1 })
  })

server.tool('test_input_required_result_multiple_inputs',
  { mrtr: true, description: 'SEP-2322 heterogeneous inputRequests fixture' },
  (args, ctx) => {
    if (answered(ctx, 'user_name', 'greeting', 'client_roots')) {
      stateOf(ctx, 'multiple-inputs')
      return 'All input received'
    }
    return ctx.inputRequired({
      user_name: ask('What is your name?', 'name'),
      greeting: sampleRequest('Generate a greeting', { maxTokens: 50 }),
      client_roots: rootsRequest()
    }, { flow: 'multiple-inputs', round: 1 })
  })

server.tool('test_input_required_result_multi_round',
  { mrtr: true, description: 'SEP-2322 evolving multi-round continuation fixture' },
  async (args, ctx) => {
    const state = ctx.decodeState()
    if (state == null) {
      return ctx.inputRequired({ step1: ask('Step 1: What is your name?', 'name') },
        { flow: 'multi-round', round: 1 })
    }
    if (state.flow !== 'multi-round' || ![1, 2].includes(state.round)) {
      throw new McpError(-32602, 'requestState belongs to another flow or round')
    }
    if (state.round === 1) {
      if (!answered(ctx, 'step1')) throw new McpError(-32602, 'step1 response is required')
      return ctx.inputRequired({ step2: ask('Step 2: What is your favorite color?', 'color') },
        { flow: 'multi-round', round: 2 })
    }
    if (!answered(ctx, 'step2')) throw new McpError(-32602, 'step2 response is required')
    return 'Multi-round input complete'
  })

server.tool('test_input_required_result_tampered_state',
  { mrtr: true, description: 'SEP-2322 tampered requestState rejection fixture' },
  (args, ctx) => {
    // decodeState throws invalid-params when the token was altered.
    if (ctx.decodeState() == null) {
      return ctx.inputRequired({ confirm: ask('Please confirm', 'ok', 'boolean') },
        { flow: 'tampered-state', round: 1 })
    }
    stateOf(ctx, 'tampered-state')
    return 'State validated'
  })

server.tool('test_input_required_result_capabilities',
  { mrtr: true, description: 'SEP-2322 per-request capability filtering fixture' },
  () => new InputRequired({
    inputRequests: {
      sampling_only: sampleRequest('Generate a capability-safe response', { maxTokens: 50 })
    }
  }))

// ---------------------------------------------------------------------------
// Resources
// ---------------------------------------------------------------------------

server.resource('test://static-text', {
  name: 'Static Text Resource',
  description: 'A static text resource for conformance testing',
  mimeType: 'text/plain'
}, () => 'This is static text content')

server.resource('test://static-binary', {
  name: 'Static Binary Resource',
  description: 'A static binary resource (1x1 PNG) for conformance testing',
  mimeType: 'image/png'
}, () => RED_PIXEL_PNG)

server.resource('test://embedded-resource', {
  name: 'Embedded Resource',
  description: 'A text resource referenced by the embedded resource tool',
  mimeType: 'text/plain'
}, () => 'Embedded resource content')

server.resource('test://watched-resource', {
  name: 'Watched Resource',
  description: 'A resource that can be subscribed to for updates',
  mimeType: 'text/plain'
}, () => 'Watched resource content')

server.resource('test://template/{id}/data', {
  name: 'Template Resource',
  description: 'A parameterized resource template for conformance testing',
  mimeType: 'text/plain'
}, (uri, { id }) => `Template data for id: ${id}`)

// ---------------------------------------------------------------------------
// Prompts
// ---------------------------------------------------------------------------

const prompt = (description, content) => ({
  description,
  messages: [{ role: 'user', content: typeof content === 'string' ? { type: 'text', text: content } : content }]
})

server.prompt('test_simple_prompt', { description: 'A simple prompt with no arguments' },
  () => prompt('A simple test prompt', 'This is a simple prompt message'))

server.prompt('test_prompt_with_arguments', {
  description: 'A prompt that accepts arguments',
  arguments: [
    { name: 'arg1', description: 'First argument', required: true },
    { name: 'arg2', description: 'Second argument', required: true }
  ]
}, ({ arg1 = '', arg2 = '' }) => prompt('A prompt with arguments', `arg1: ${arg1}, arg2: ${arg2}`))

server.prompt('test_prompt_with_embedded_resource', {
  description: 'A prompt that embeds a resource',
  arguments: [{ name: 'resourceUri', description: 'URI of the resource to embed', required: true }]
}, ({ resourceUri = 'test://embedded-resource' }) => prompt('A prompt with an embedded resource', {
  type: 'resource',
  resource: { uri: resourceUri, mimeType: 'text/plain', text: 'Embedded resource content' }
}))

server.prompt('test_prompt_with_image', { description: 'A prompt that includes an image' },
  () => prompt('A prompt with an image', IMAGE))

server.prompt('test_input_required_result_prompt', { description: 'SEP-2322 non-tool continuation fixture' },
  (args, ctx) => {
    if (answered(ctx, 'user_context')) {
      return prompt('Prompt using client-provided context', 'Use the supplied test context')
    }
    return ctx.inputRequired({
      user_context: elicitRequest('What context should the prompt use?', {
        type: 'object',
        properties: { context: { type: 'string', description: 'Context for the prompt' } },
        required: ['context']
      })
    })
  })

const EXERCISE = `Please exercise all features of this MCP conformance server to verify it's working correctly.

## Tools to test:

1. **echo** - Echo back a message
2. **add** - Add two numbers together
3. **longRunningOperation** - Test progress notifications (watch for progress updates)
4. **sampleLLM** - Test sampling (makes a request back to you)
5. **getTinyImage** - Returns a small PNG image

## Resources to read:

1. **test://static/resource** - A static test resource
2. **test://static/resource/binary** - A binary resource

## Resource templates to try:

1. **test://dynamic/resource/{id}** - Try with different IDs like "hello" or "123"

## Prompts to get:

1. **test_simple_prompt** - A simple prompt with no arguments
2. **test_prompt_with_arguments** - Needs arg1 and arg2
3. **test_prompt_with_embedded_resource** - Embeds a resource
4. **test_prompt_with_image** - Contains an image

After testing each feature, summarize what worked and any issues found.`

server.prompt('exercise_conformance',
  { description: 'Exercise all MCP features to verify the server works correctly' },
  () => prompt('Guide for exercising all MCP conformance server features', EXERCISE))

// ---------------------------------------------------------------------------
// Completion and skills
// ---------------------------------------------------------------------------

// Registering a handler is what declares the `completions` capability; the
// suite accepts an empty list of suggestions.
server.completion(() => [])

// Skills extension (SEP-2640): a skill with supporting files and a nested
// directory, a skill under an organizational prefix, and one that is served
// but not listed.
server.skill('pdf-processing', `---
name: pdf-processing
description: Extract, fill, and assemble PDF documents
license: Apache-2.0
metadata:
  author: conformance-server
---

# PDF processing

Choose the matching template from \`templates/\`, then follow
\`references/FORMS.md\` to fill it in.
`, {
  'references/FORMS.md': '# Forms\n\nFill every field.\n',
  'templates/invoice.md': '# Invoice\n\nCustomer:\nAmount:\n',
  'templates/purchase-order.md': '# Purchase order\n\nSupplier:\nItems:\n',
  'templates/regional/eu-invoice.md': '# EU invoice\n\nVAT:\n'
})
server.skill('acme/billing/refunds', `---
name: refunds
description: Process customer refund requests per company policy
---

# Refunds

Use \`examples/email.md\` as the reply template.
`, { 'examples/email.md': 'Dear customer,\n\nYour refund is on its way.\n' })
server.skill('acme/billing/chargebacks', `---
name: chargebacks
description: Respond to card chargebacks
---

# Chargebacks

This skill is served by skills/get but left out of skills/list.
`, {}, { listed: false })

function option (name, fallback) {
  const at = process.argv.indexOf(`--${name}`)
  return at > 0 && process.argv[at + 1] !== undefined ? process.argv[at + 1] : fallback
}

const transport = option('transport', 'http')
if (transport === 'stdio') {
  await server.listen({ transport: 'stdio' })
} else {
  // sampling: true lets handlers send sampling and elicitation requests to
  // the client over HTTP.
  const handle = await server.listen({
    host: option('host', '127.0.0.1'), port: Number(option('port', 3001)), path: '/mcp', sampling: true
  })
  console.error(`conformance server on ${handle.url}`)
}
