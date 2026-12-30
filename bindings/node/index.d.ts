// Types for @tower-mcp/server. Hand-written; zod is an optional peer, so zod
// schemas are described structurally and nothing here imports it.

/** A JSON value. */
export type Json = null | boolean | number | string | Json[] | { [key: string]: Json }

/** A JSON Schema object. */
export type JsonSchema = { [key: string]: unknown }

/** Any zod schema (v3 or v4), recognised by shape. */
export interface ZodLike<Output = unknown> {
  readonly _output?: Output
  readonly _def?: unknown
  readonly _zod?: unknown
}

/** A zod raw shape: `{ name: z.string(), ... }`. */
export type ZodShape = { [key: string]: ZodLike }

type OutputOf<T> = T extends { _zod: { output: infer O } } ? O : T extends { _output: infer O } ? O : unknown

type Flatten<T> = { [K in keyof T]: T[K] } & {}

/** The parsed value of a zod schema or raw shape. */
export type Parsed<S> =
  S extends ZodLike ? OutputOf<S>
    : S extends ZodShape ? Flatten<
        { [K in keyof S as undefined extends OutputOf<S[K]> ? never : K]: OutputOf<S[K]> } &
        { [K in keyof S as undefined extends OutputOf<S[K]> ? K : never]?: OutputOf<S[K]> }>
      : Record<string, any>

export type TextContent = { type: 'text', text: string, annotations?: object, _meta?: object }
export type ImageContent = { type: 'image', data: string, mimeType: string, annotations?: object, _meta?: object }
export type AudioContent = { type: 'audio', data: string, mimeType: string, annotations?: object, _meta?: object }
export type ResourceLink = { type: 'resource_link', uri: string, name: string, [key: string]: unknown }
export type EmbeddedResource = { type: 'resource', resource: ResourceContents, annotations?: object, _meta?: object }
export type ContentBlock = TextContent | ImageContent | AudioContent | ResourceLink | EmbeddedResource

export interface CallToolResult {
  content?: ContentBlock[]
  structuredContent?: { [key: string]: unknown }
  isError?: boolean
  _meta?: { [key: string]: unknown }
}

export type ResourceContents =
  { uri: string, mimeType?: string, text: string, _meta?: object } |
  { uri: string, mimeType?: string, blob: string, _meta?: object }

export interface ReadResourceResult {
  contents: ResourceContents[]
  _meta?: { [key: string]: unknown }
}

export interface PromptMessage {
  role: 'user' | 'assistant'
  content: ContentBlock | string
}

export interface GetPromptResult {
  description?: string
  messages: PromptMessage[]
  _meta?: { [key: string]: unknown }
}

export interface ToolAnnotations {
  title?: string
  readOnlyHint?: boolean
  destructiveHint?: boolean
  idempotentHint?: boolean
  openWorldHint?: boolean
}

export type LogLevel = 'debug' | 'info' | 'notice' | 'warning' | 'error' | 'critical' | 'alert' | 'emergency'

type MaybePromise<T> = T | Promise<T>

/**
 * What a tool may return: text; a full result (`{ content: [...] }`), passed
 * through; a content block or a list of them; nothing; or any other JSON
 * value, sent as `structuredContent` (objects) plus the same JSON as text.
 */
export type ToolReturn = string | CallToolResult | ContentBlock | Array<ContentBlock | string> | InputRequired | void | null | object | number | boolean

/** What a resource may return: text, bytes, a full result, or a JSON value. */
export type ResourceReturn = string | Uint8Array | ReadResourceResult | object | number | boolean | null

/** What a prompt may return: text (one user message), messages, or a full result. */
export type PromptReturn = string | PromptMessage | Array<PromptMessage | string> | GetPromptResult

/**
 * The request context, the last argument of every handler. It also answers to
 * the names of the official SDK's `extra`.
 */
export declare class Context {
  /** The JSON-RPC id of the request. */
  readonly requestId: string | number
  /** The client's `clientInfo`, if known. */
  readonly clientInfo: { name: string, version: string, title?: string } | null
  /** The request's `_meta`. */
  readonly requestMeta: { [key: string]: unknown } | null
  /** Same as `requestMeta` (the SDK's name), `undefined` when absent. */
  readonly _meta: { progressToken?: string | number, [key: string]: unknown } | undefined
  readonly progressToken: string | number | null
  /** Answers to a previous `InputRequired` (2026-07-28). */
  readonly inputResponses: { [key: string]: unknown } | null
  /** The opaque `requestState` the client sent back (2026-07-28). */
  readonly requestState: string | null
  /** The client can answer `sampling/createMessage`. */
  readonly canSample: boolean
  /** The client can answer `elicitation/create`. */
  readonly canElicit: boolean
  /** The engine's key for the session of this request; `undefined` where there is none (stdio, stateless). Not the `Mcp-Session-Id` header. */
  readonly sessionId: string | undefined
  /** The capabilities the client declared in `initialize`. */
  readonly clientCapabilities: { [name: string]: unknown } | null
  /** Protocol version, client info and capabilities a 2026-07-28 client sends with each request. */
  readonly perRequestMeta: { [key: string]: unknown } | null
  /** Who the transport authenticated (`listen({ auth })`), or `null`. */
  readonly auth: AuthIdentity | null
  /** `auth` in the shape of the official SDK's `extra.authInfo`; `undefined` without auth. The raw token is not kept: `token` is `''`. */
  readonly authInfo: { token: string, clientId: string, scopes: string[], extra: AuthIdentity } | undefined
  /** Aborts when the client cancels the request or disconnects. */
  readonly signal: AbortSignal

  isCancelled(): boolean
  /** Send `notifications/progress`, if the client asked for progress. */
  progress(progress: number, total?: number, message?: string): void
  /** Send `notifications/message`. */
  log(level: LogLevel, data: unknown, logger?: string): void
  debug(data: unknown, logger?: string): void
  info(data: unknown, logger?: string): void
  warning(data: unknown, logger?: string): void
  error(data: unknown, logger?: string): void
  notifyResourceUpdated(uri: string): boolean
  notifyToolsListChanged(): boolean
  notifyPromptsListChanged(): boolean
  notifyResourcesListChanged(): boolean

  /** Sign a value into a `requestState` token (needs `requestStateKey`). */
  encodeState(state: unknown): string
  /** Verify and decode a token; without an argument, the request's own. */
  decodeState(token?: string): unknown
  /** What an `mrtr` tool returns to ask the client for more input: `requests` by key, and state to get back (signed when `requestStateKey` is set). */
  inputRequired(requests: { [key: string]: InputRequest }, state?: unknown): InputRequired

  /** `sampling/createMessage`: `params` is the request's params. */
  sample(params: object): Promise<any>
  /** `elicitation/create`: `params` is the request's params. */
  elicit(params: { message: string, requestedSchema?: JsonSchema, [key: string]: unknown }): Promise<{ action: 'accept' | 'decline' | 'cancel', content?: { [key: string]: unknown } }>
  /** `roots/list`. */
  listRoots(): Promise<{ roots: Array<{ uri: string, name?: string }> }>
  /** Any server-to-client request. */
  request(method: string, params?: object): Promise<any>

  /** The official SDK's `extra.sendRequest`. The result schema, if given, is not applied. */
  sendRequest(request: { method: string, params?: object }, resultSchema?: unknown, options?: unknown): Promise<any>
  /** The official SDK's `extra.sendNotification`: progress, message and the list/resource change notifications. */
  sendNotification(notification: { method: string, params?: object }): Promise<void>
}

/** The identity the engine's auth layer established for a request. */
export interface AuthIdentity {
  subject?: string
  client_id?: string
  scopes?: string[]
  claims?: { [name: string]: unknown }
  token_type?: string
  [key: string]: unknown
}

/** One entry of `inputRequests` (2026-07-28): a request the client answers before calling again. */
export type InputRequest = { method: string, params?: object }
/** `elicitation/create` as an input request. */
export declare function elicitRequest(message: string, requestedSchema?: JsonSchema, extra?: object): InputRequest
/** `sampling/createMessage` as an input request. `maxTokens` defaults to 1024. */
export declare function sampleRequest(messages: object[], extra?: object): InputRequest
/** `roots/list` as an input request. */
export declare function rootsRequest(): InputRequest

/** The official SDK's name for the handler context. */
export type RequestHandlerExtra = Context

export interface ServerInfo {
  name: string
  version?: string
  title?: string
  description?: string
  websiteUrl?: string
}

/** Options of the engine. They may be given in either constructor argument. */
export interface ServerOptions {
  instructions?: string
  /** TTL hint on list responses, in milliseconds. */
  listTtlMs?: number
  /** TTL hint on read responses, in milliseconds. */
  readTtlMs?: number
  /** Page size of list responses. */
  pageSize?: number
  /** Key for signed `requestState` tokens (at least 32 bytes). */
  requestStateKey?: string
  requestStateTtlSecs?: number
  /** Allow registrations to be added, updated and removed after `listen()`. */
  dynamic?: boolean
  /** Advertise the logging capability. */
  logging?: boolean
  toolsListChanged?: boolean
  promptsListChanged?: boolean
  resourcesListChanged?: boolean
  resourceSubscriptions?: boolean
  /**
   * Over stdio, let handlers send requests to the client (sampling, elicitation, roots). Default `true`.
   * `false` selects the engine's one-way stdio transport, which answers requests strictly one at a time.
   */
  stdioClientRequests?: boolean
  /**
   * With `stdioClientRequests`: hold back what follows `initialize` on stdin until it has been answered,
   * so that input piped in at once is served in order. Default `true`.
   */
  stdioHandshakeBarrier?: boolean
  /**
   * With `stdioClientRequests`: start handlers in the order their requests were read from stdin, as the
   * official SDK does, also when several requests arrive at once. A request is passed on once the one
   * before it has reached its handler or been answered (at most 200 ms later). Default `true`.
   */
  stdioOrderedDispatch?: boolean
  /** List tools, resources and prompts in the order they were registered instead of by name. Default: `McpServer` yes, `Server` no. */
  registrationOrder?: boolean
  /** With `dynamic`: the kinds (`'tools'`, `'resources'`, `'prompts'`) that can change while serving, and are advertised even when empty. Default: all for `Server`, those with a registration for `McpServer`. */
  dynamicKinds?: Array<'tools' | 'resources' | 'prompts'>
  /** The text of the `isError` result for a call to an unknown tool (`{name}` is replaced). Without it the engine answers with a JSON-RPC error. */
  unknownToolResult?: string
  /** Protocol extensions to declare: identifier to settings. */
  extensions?: { [identifier: string]: unknown }
  /** Accepted for the official SDK's signature; capabilities follow from what is registered. */
  capabilities?: { logging?: object, resources?: { subscribe?: boolean, [key: string]: unknown }, [key: string]: unknown }
  /** Any other engine option, passed through as is. */
  [option: string]: unknown
}

export interface ToolConfig<Input = unknown, Output = unknown> {
  title?: string
  description?: string
  /** A JSON Schema object, a zod object schema, or a zod raw shape. */
  inputSchema?: Input
  /** A JSON Schema object, a zod object schema, or a zod raw shape. */
  outputSchema?: Output
  annotations?: ToolAnnotations
  /** Members of `annotations` beyond the ones the protocol names, listed with the tool (tools registered before `listen()`). */
  annotationsExtra?: { [key: string]: unknown }
  _meta?: { [key: string]: unknown }
  /** The handler may return `InputRequired` (2026-07-28). */
  mrtr?: boolean
  /** Do not validate arguments in the engine. On by default when zod validates. */
  skipInputValidation?: boolean
  skipOutputValidation?: boolean
  taskSupport?: 'forbidden' | 'optional' | 'required'
  requiredClientCapabilities?: object
}

export interface ResourceConfig {
  name?: string
  title?: string
  description?: string
  mimeType?: string
  size?: number
  annotations?: object
  _meta?: { [key: string]: unknown }
}

export interface PromptArgument {
  name: string
  title?: string
  description?: string
  required?: boolean
}

export interface PromptConfig<Args = unknown> {
  title?: string
  description?: string
  /** A zod raw shape; arguments are parsed with it. */
  argsSchema?: Args
  /** Or the wire shape directly. */
  arguments?: PromptArgument[]
  _meta?: { [key: string]: unknown }
}

/** Returned by every registration. `update`, `enable`, `disable` and `remove` work before `listen()`, and after it on a `dynamic` server. */
export interface Registered {
  readonly enabled: boolean
  enable(): void
  disable(): void
  remove(): void
  update(updates: {
    name?: string | null
    title?: string
    description?: string
    paramsSchema?: unknown
    outputSchema?: unknown
    argsSchema?: unknown
    annotations?: ToolAnnotations
    metadata?: ResourceConfig
    _meta?: { [key: string]: unknown }
    callback?: (...args: any[]) => unknown
    enabled?: boolean
  }): void
}
export type RegisteredTool = Registered
export type RegisteredResource = Registered
export type RegisteredResourceTemplate = Registered
export type RegisteredPrompt = Registered

export type ToolHandler<S> = (args: Parsed<S>, ctx: Context) => MaybePromise<ToolReturn>
export type ResourceHandler = (uri: URL, ctx: Context) => MaybePromise<ResourceReturn>
export type TemplateHandler = (uri: URL, variables: { [name: string]: string }, ctx: Context) => MaybePromise<ResourceReturn>
export type PromptHandler<S> = (args: Parsed<S>, ctx: Context) => MaybePromise<PromptReturn>

export interface CompleteParams {
  ref: { type: 'ref/prompt', name: string } | { type: 'ref/resource', uri: string }
  argument: { name: string, value: string }
  context?: { arguments?: { [name: string]: string } }
}

export type CompleteCallback = (value: string, context?: { arguments?: { [name: string]: string } }) => MaybePromise<string[]>

/** A URI template for `resource()` / `registerResource()`, as in the official SDK. */
export declare class ResourceTemplate {
  constructor(uriTemplate: string, callbacks?: {
    /** Accepted for the official SDK's signature. The engine lists templates, not their expansions. */
    list?: unknown
    complete?: { [variable: string]: CompleteCallback }
  })
  readonly uriTemplate: string
  completeCallback(variable: string): CompleteCallback | undefined
}

/** Accepted by `connect()` so that a stdio server ports without edits. */
export declare class StdioServerTransport {}

export interface ListenOptions {
  /** `'http'` (streamable HTTP, the default) or `'stdio'`. */
  transport?: 'http' | 'stdio' | 'streamable-http'
  /** Interface to bind. Default `127.0.0.1`. */
  host?: string
  /** Port to bind; 0 picks a free one. Default 8000. */
  port?: number
  /** Path of the MCP endpoint. Default `/mcp`. */
  path?: string
  /** Engine threads. Default: the number of cores, at most 4. */
  workers?: number
  /** Allow handlers to send requests to the client (sampling, elicitation) over HTTP. Default: `McpServer` yes, `Server` no. */
  sampling?: boolean
  /** Authenticate requests: bearer tokens, API keys, JWT or OAuth resource-server metadata. See bindings/core/AUTH.md. */
  auth?: { type: string, [key: string]: unknown }
  /** Answer POSTs with SSE (`true`) or plain JSON where possible (`false`, the default). */
  sseResponses?: boolean
  /**
   * Write a call's progress and log notifications on its own POST response
   * (SSE). On unless `false`, which leaves them to the session's GET stream.
   */
  postNotifications?: boolean
  disableOriginValidation?: boolean
  disableHostValidation?: boolean
  allowedOrigins?: string[]
  allowedHosts?: string[]
  /** Largest accepted request body, in bytes. */
  maxBodySize?: number
  sessionTtlSecs?: number
  maxSessions?: number
  /** Protocol versions to serve; default all the engine has. */
  protocolVersions?: string[]
  /** Headers added to every HTTP response. */
  responseHeaders?: { [name: string]: string }
  /** Called if the transport stops with an error. Default: a line on stderr. */
  onError?: (error: Error) => void
  /** Any other HTTP option of the engine, passed through as is. */
  [option: string]: unknown
}

export interface Listening {
  transport: 'http' | 'stdio'
  host: string
  /** The bound port (HTTP), else 0. */
  port: number
  /** `http://host:port/path` (HTTP). */
  url: string | undefined
  /** Settles when the transport has stopped: stdin closed, `close()`, or an error (rejects). */
  closed: Promise<void>
  /**
   * Stop serving and release the engine's threads. A listening server is
   * never garbage-collected (the engine holds its handlers), so it runs until
   * this is called or the process ends.
   */
  close(): Promise<void>
}

/** An MCP server. Register handlers, then `listen()`. */
export declare class Server {
  constructor(info: ServerInfo & ServerOptions | string, options?: ServerOptions)
  readonly name: string
  readonly version: string
  /** This same object: where the official SDK keeps its low-level server. */
  readonly server: this

  /** Register a tool. The handler is `(args, ctx)`. */
  tool<S extends JsonSchema | ZodLike | ZodShape>(name: string, config: ToolConfig<S>, handler: ToolHandler<S>): RegisteredTool
  // The official SDK's positional forms.
  tool(name: string, cb: (ctx: Context) => MaybePromise<ToolReturn>): RegisteredTool
  tool(name: string, description: string, cb: (ctx: Context) => MaybePromise<ToolReturn>): RegisteredTool
  tool<S extends ZodShape>(name: string, paramsSchemaOrAnnotations: S | ToolAnnotations, cb: ToolHandler<S>): RegisteredTool
  tool<S extends ZodShape>(name: string, description: string, paramsSchemaOrAnnotations: S | ToolAnnotations, cb: ToolHandler<S>): RegisteredTool
  tool<S extends ZodShape>(name: string, paramsSchema: S, annotations: ToolAnnotations, cb: ToolHandler<S>): RegisteredTool
  tool<S extends ZodShape>(name: string, description: string, paramsSchema: S, annotations: ToolAnnotations, cb: ToolHandler<S>): RegisteredTool

  /** The official SDK's `registerTool`. Without `inputSchema` the callback gets only the context. */
  registerTool<S extends JsonSchema | ZodLike | ZodShape>(name: string, config: ToolConfig<S> & { inputSchema: S }, cb: ToolHandler<S>): RegisteredTool
  registerTool(name: string, config: ToolConfig<undefined>, cb: (ctx: Context) => MaybePromise<ToolReturn>): RegisteredTool

  /** Register a resource by URI; a URI with `{placeholders}` is a template. */
  resource(uri: string, handler: ResourceHandler | TemplateHandler): RegisteredResource
  resource(uri: string, config: ResourceConfig, handler: ResourceHandler | TemplateHandler): RegisteredResource
  // The official SDK's forms.
  resource(name: string, uri: string, cb: ResourceHandler): RegisteredResource
  resource(name: string, uri: string, metadata: ResourceConfig, cb: ResourceHandler): RegisteredResource
  resource(name: string, template: ResourceTemplate, cb: TemplateHandler): RegisteredResourceTemplate
  resource(name: string, template: ResourceTemplate, metadata: ResourceConfig, cb: TemplateHandler): RegisteredResourceTemplate
  registerResource(name: string, uri: string, config: ResourceConfig, cb: ResourceHandler): RegisteredResource
  registerResource(name: string, template: ResourceTemplate, config: ResourceConfig, cb: TemplateHandler): RegisteredResourceTemplate

  /** Register a prompt. With `arguments` (wire shape) the handler is `(args, ctx)`. */
  prompt<S extends ZodShape>(name: string, config: PromptConfig<S>, handler: PromptHandler<S>): RegisteredPrompt
  // The official SDK's positional forms.
  prompt(name: string, cb: (ctx: Context) => MaybePromise<PromptReturn>): RegisteredPrompt
  prompt(name: string, description: string, cb: (ctx: Context) => MaybePromise<PromptReturn>): RegisteredPrompt
  prompt<S extends ZodShape>(name: string, argsSchema: S, cb: PromptHandler<S>): RegisteredPrompt
  prompt<S extends ZodShape>(name: string, description: string, argsSchema: S, cb: PromptHandler<S>): RegisteredPrompt
  /** The official SDK's `registerPrompt`. Without `argsSchema` the callback gets only the context. */
  registerPrompt<S extends ZodShape>(name: string, config: PromptConfig<S> & { argsSchema: S }, cb: PromptHandler<S>): RegisteredPrompt
  registerPrompt(name: string, config: PromptConfig<undefined>, cb: (ctx: Context) => MaybePromise<PromptReturn>): RegisteredPrompt

  /** Register the `completion/complete` handler. Without one, `completable()` arguments and `ResourceTemplate` callbacks answer. */
  completion(handler: (params: CompleteParams, ctx: Context) => MaybePromise<string[] | { completion: { values: string[], total?: number, hasMore?: boolean } }>): this

  /** Serve a skill (SEP-2640): its `SKILL.md` and files, as resources under `skill://<path>/`. Before `listen()`. */
  skill(path: string, skillMd: string, files?: { [name: string]: string | Uint8Array }, options?: { listed?: boolean }): this
  /** Serve every skill found under a directory. Before `listen()`. */
  skillsDir(path: string): this

  /** Start serving; resolves once the listener is bound. */
  listen(options?: ListenOptions): Promise<Listening>
  /** `connect(new StdioServerTransport())` starts the stdio transport. Anything else is refused: use `listen()`. */
  connect(transport: object): Promise<void>
  /** Stop serving. */
  close(): Promise<void>
  isConnected(): boolean

  // Notifications that no request caused. They reach every HTTP session;
  // `false` means no transport took it (not listening, or stdio).
  sendToolListChanged(): boolean
  sendResourceListChanged(): boolean
  sendPromptListChanged(): boolean
  sendResourceUpdated(params: { uri: string } | string): boolean
  sendLoggingMessage(params: { level: LogLevel, data: unknown, logger?: string }): Promise<boolean>
}

/**
 * `Server` with the official SDK's (1.x) defaults: every throw from a tool,
 * a call to an unknown tool and invalid arguments are `isError` results,
 * lists are in registration order, completion results carry `total` and
 * `hasMore`, handlers may ask the client over HTTP, and logging and resource
 * subscriptions are advertised only when asked for. For the SDK's exact
 * behaviour, including the low-level `Server`, import from
 * `@tower-mcp/server/sdk/...` instead.
 */
export declare class McpServer extends Server {}

/** A JSON-RPC error with an explicit code. `message` is `MCP error <code>: <message>`, as in the official SDK. */
export declare class McpError extends Error {
  constructor(code: number, message: string, data?: unknown)
  readonly code: number
  readonly data: unknown
}

/** Throw from a tool to return a result with `isError: true` and this text. */
export declare class ToolError extends Error {
  constructor(message: string)
}

export declare const ErrorCode: {
  readonly ConnectionClosed: -32000
  readonly RequestTimeout: -32001
  readonly UrlElicitationRequired: -32042
  readonly ParseError: -32700
  readonly InvalidRequest: -32600
  readonly MethodNotFound: -32601
  readonly InvalidParams: -32602
  readonly InternalError: -32603
}

/** Return from an `mrtr` tool to ask the client for more input (2026-07-28). `value` is an `InputRequiredResult`. */
export declare class InputRequired {
  constructor(value: { inputRequests?: { [key: string]: unknown }, requestState?: string, [key: string]: unknown })
  readonly value: object
}

/** Attach a completion callback to a zod prompt argument, as in the official SDK. */
export declare function completable<T>(schema: T, complete: CompleteCallback): T

/** Version of the tower-mcp engine inside the addon. */
export declare const engineVersion: string
/** Version of this package. */
export declare const version: string

declare const api: {
  Server: typeof Server
  McpServer: typeof McpServer
  Context: typeof Context
  ResourceTemplate: typeof ResourceTemplate
  StdioServerTransport: typeof StdioServerTransport
  McpError: typeof McpError
  ToolError: typeof ToolError
  ErrorCode: typeof ErrorCode
  InputRequired: typeof InputRequired
  completable: typeof completable
  elicitRequest: typeof elicitRequest
  sampleRequest: typeof sampleRequest
  rootsRequest: typeof rootsRequest
  engineVersion: string
  version: string
}
export default api
