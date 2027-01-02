// Types of the official SDK's server API as served from `@tower-mcp/server/sdk/*`
// (SDK 1.x names) and `@tower-mcp/server/v2` (SDK 2.x names). They are loose on
// purpose: a ported server keeps the SDK's own types for its messages, and this
// file only has to accept what such a server passes.
import type { CompleteCallback, ListenOptions, LogLevel, RequestHandlerExtra } from './index'

type MaybePromise<T> = T | Promise<T>
type AnySchema = object

/** A request or notification schema of the SDK: only its method is used. */
export interface MethodSchema { readonly method: string, parse(value: unknown): any, safeParse(value: unknown): { success: true, data: any } }
export declare const InitializeRequestSchema: MethodSchema
export declare const PingRequestSchema: MethodSchema
export declare const ListToolsRequestSchema: MethodSchema
export declare const CallToolRequestSchema: MethodSchema
export declare const ListResourcesRequestSchema: MethodSchema
export declare const ListResourceTemplatesRequestSchema: MethodSchema
export declare const ReadResourceRequestSchema: MethodSchema
export declare const SubscribeRequestSchema: MethodSchema
export declare const UnsubscribeRequestSchema: MethodSchema
export declare const ListPromptsRequestSchema: MethodSchema
export declare const GetPromptRequestSchema: MethodSchema
export declare const CompleteRequestSchema: MethodSchema
export declare const SetLevelRequestSchema: MethodSchema
export declare const CreateMessageRequestSchema: MethodSchema
export declare const ElicitRequestSchema: MethodSchema
export declare const ListRootsRequestSchema: MethodSchema
export declare const InitializedNotificationSchema: MethodSchema
export declare const CancelledNotificationSchema: MethodSchema
export declare const ProgressNotificationSchema: MethodSchema
export declare const RootsListChangedNotificationSchema: MethodSchema
export declare const LoggingMessageNotificationSchema: MethodSchema
export declare const ResourceUpdatedNotificationSchema: MethodSchema
export declare const ResourceListChangedNotificationSchema: MethodSchema
export declare const ToolListChangedNotificationSchema: MethodSchema
export declare const PromptListChangedNotificationSchema: MethodSchema
export declare const EmptyResultSchema: MethodSchema
export declare const CallToolResultSchema: MethodSchema
export declare const CreateMessageResultSchema: MethodSchema
export declare const ElicitResultSchema: MethodSchema
export declare const ListRootsResultSchema: MethodSchema
export declare const ListToolsResultSchema: MethodSchema
export declare const ListResourcesResultSchema: MethodSchema
export declare const ReadResourceResultSchema: MethodSchema
export declare const GetPromptResultSchema: MethodSchema
export declare const CompleteResultSchema: MethodSchema
export declare const InitializeResultSchema: MethodSchema

export declare const LATEST_PROTOCOL_VERSION: string
export declare const DEFAULT_NEGOTIATED_PROTOCOL_VERSION: string
export declare const SUPPORTED_PROTOCOL_VERSIONS: string[]
export declare const JSONRPC_VERSION: '2.0'
export declare const ErrorCode: typeof import('./index').ErrorCode
export declare const ProtocolErrorCode: typeof import('./index').ErrorCode & { readonly ResourceNotFound: -32002, readonly MissingRequiredClientCapability: -32003 }

/** SDK 1.x. `message` is `MCP error <code>: <message>`. */
export declare class McpError extends Error {
  constructor(code: number, message: string, data?: unknown)
  readonly code: number
  readonly data: unknown
  static fromError(code: number, message: string, data?: unknown): McpError
}
/** SDK 2.x. */
export declare class ProtocolError extends Error {
  constructor(code: number, message: string, data?: unknown)
  readonly code: number
  readonly data: unknown
  static fromError(code: number, message: string, data?: unknown): ProtocolError
}
export declare class ResourceNotFoundError extends ProtocolError {
  constructor(uri: string, message?: string)
  readonly uri: string
}
export declare class UrlElicitationRequiredError extends ProtocolError {
  constructor(elicitations: object[], message?: string)
  readonly elicitations: object[]
}

export declare class UriTemplate {
  static isTemplate(text: string): boolean
  constructor(template: string)
  readonly variableNames: string[]
  expand(variables: { [name: string]: string | string[] }): string
  match(uri: string): { [name: string]: string | string[] } | null
  toString(): string
}
export declare class ResourceTemplate {
  constructor(uriTemplate: string | UriTemplate, callbacks: {
    list: ((extra: any) => MaybePromise<{ resources: object[] }>) | undefined
    complete?: { [variable: string]: CompleteCallback }
  })
  readonly uriTemplate: UriTemplate
  readonly listCallback: ((extra: any) => MaybePromise<{ resources: object[] }>) | undefined
  completeCallback(variable: string): CompleteCallback | undefined
}
export declare function completable<T>(schema: T, complete: CompleteCallback): T
/** SDK 1.x `server/zod-json-schema-compat.js`: JSON Schema of a zod 3 or zod 4 schema. */
export declare function toJsonSchemaCompat(schema: unknown, opts?: { strictUnions?: boolean, pipeStrategy?: 'input' | 'output', target?: string }): Record<string, unknown>
export declare function isInitializeRequest(value: unknown): boolean

/** Starts the engine's stdio transport when passed to `connect()`. */
export declare class StdioServerTransport {
  start(): Promise<void>
  close(): Promise<void>
}
/**
 * Starts the engine's streamable HTTP listener when passed to `connect()`:
 * `{ port, host, path }` and the other options of `listen()`. The SDK's own
 * options are accepted. `handleRequest` throws: the engine listens itself.
 */
export declare class StreamableHTTPServerTransport {
  constructor(options?: ListenOptions & { sessionIdGenerator?: unknown, enableJsonResponse?: boolean, [option: string]: unknown })
  /** `http://host:port/path`, once connected. */
  url: string | undefined
  sessionId: string | undefined
  start(): Promise<void>
  close(): Promise<void>
  handleRequest(...args: unknown[]): Promise<never>
}
export { StreamableHTTPServerTransport as NodeStreamableHTTPServerTransport, StreamableHTTPServerTransport as WebStandardStreamableHTTPServerTransport }

export interface Implementation { name: string, version: string, title?: string, description?: string, websiteUrl?: string, [key: string]: unknown }
export interface ServerOptions {
  capabilities?: { [name: string]: any }
  instructions?: string
  /** Options of the tower-mcp engine (`pageSize`, `requestStateKey`, ...). */
  engine?: { [option: string]: unknown }
  /**
   * Check the result of `tools/call` as SDK 1.24 and later do (unknown members of a
   * content block dropped, a malformed block answered with -32602). Default: on,
   * unless `supportedProtocolVersions` is a list without `2025-11-25`, as on an
   * older SDK, which sends whatever the handler returns.
   */
  toolResultValidation?: boolean
  [option: string]: unknown
}

/** SDK 2.x handler context. */
export interface ServerContext {
  sessionId: string | undefined
  mcpReq: {
    id: string | number
    method: string
    _meta: { [key: string]: unknown } | undefined
    signal: AbortSignal
    send(request: { method: string, params?: object }, resultSchema?: unknown, options?: unknown): Promise<any>
    notify(notification: { method: string, params?: object }): Promise<void>
    log(level: LogLevel, data: unknown, logger?: string): Promise<void>
    elicitInput(params: object, options?: unknown): Promise<any>
    requestSampling(params: object, options?: unknown): Promise<any>
  }
  http?: { authInfo?: { token: string, clientId: string, scopes: string[], extra?: object } }
}
export type Extra = RequestHandlerExtra & ServerContext

/** The SDK's low-level server: one handler per request method. */
export declare class Server {
  constructor(serverInfo: Implementation, options?: ServerOptions)
  onclose: (() => void) | undefined
  onerror: ((error: Error) => void) | undefined
  oninitialized: (() => void) | undefined
  readonly transport: object | undefined
  /** `schema` is a request schema (1.x) or a method name (2.x). The handler's result is the response. */
  setRequestHandler(schema: MethodSchema | AnySchema | string, handler: (request: { method: string, params: any }, extra: any) => MaybePromise<any>): void
  removeRequestHandler(method: string): void
  assertCanSetRequestHandler(method: string): void
  /** Only `notifications/initialized` handlers run (at the first request); the engine consumes the others. */
  setNotificationHandler(schema: MethodSchema | AnySchema | string, handler: (notification: any) => MaybePromise<void>): void
  removeNotificationHandler(method: string): void
  registerCapabilities(capabilities: { [name: string]: any }): void
  getCapabilities(): { [name: string]: any }
  getClientCapabilities(): { [name: string]: any } | undefined
  getClientVersion(): Implementation | undefined
  connect(transport?: StdioServerTransport | StreamableHTTPServerTransport): Promise<void>
  close(): Promise<void>
  request(request: { method: string, params?: object }, resultSchema?: unknown, options?: unknown): Promise<any>
  ping(): Promise<any>
  createMessage(params: object, options?: unknown): Promise<any>
  elicitInput(params: object, options?: unknown): Promise<any>
  listRoots(params?: object, options?: unknown): Promise<{ roots: Array<{ uri: string, name?: string }> }>
  notification(notification: { method: string, params?: object }): Promise<void>
  sendLoggingMessage(params: { level: LogLevel, data: unknown, logger?: string }, sessionId?: string): Promise<void>
  sendResourceUpdated(params: { uri: string }): Promise<void>
  sendResourceListChanged(): Promise<void>
  sendToolListChanged(): Promise<void>
  sendPromptListChanged(): Promise<void>
}

export interface Registered {
  enabled: boolean
  enable(): void
  disable(): void
  remove(): void
  update(updates: { [key: string]: any }): void
  [key: string]: any
}
export type RegisteredTool = Registered
export type RegisteredResource = Registered
export type RegisteredResourceTemplate = Registered
export type RegisteredPrompt = Registered

type Callback = (...args: any[]) => MaybePromise<any>

/** The SDK's `McpServer`. From `/sdk/*` it behaves as SDK 1.x, from `/v2` as SDK 2.x (which has no `tool()`, `resource()`, `prompt()`). */
export declare class McpServer {
  constructor(serverInfo: Implementation, options?: ServerOptions)
  readonly server: Server
  connect(transport?: StdioServerTransport | StreamableHTTPServerTransport): Promise<void>
  close(): Promise<void>
  isConnected(): boolean
  tool(name: string, cb: Callback): RegisteredTool
  tool(name: string, descriptionOrSchemaOrAnnotations: string | object, cb: Callback): RegisteredTool
  tool(name: string, descriptionOrSchema: string | object, schemaOrAnnotations: object, cb: Callback): RegisteredTool
  tool(name: string, description: string, paramsSchema: object, annotations: object, cb: Callback): RegisteredTool
  registerTool(name: string, config: { title?: string, description?: string, inputSchema?: AnySchema, outputSchema?: AnySchema, annotations?: object, icons?: object[], _meta?: object }, cb: Callback): RegisteredTool
  resource(name: string, uriOrTemplate: string | ResourceTemplate, cb: Callback): Registered
  resource(name: string, uriOrTemplate: string | ResourceTemplate, metadata: object, cb: Callback): Registered
  registerResource(name: string, uriOrTemplate: string | ResourceTemplate, config: { title?: string, description?: string, mimeType?: string, [key: string]: unknown }, cb: Callback): Registered
  prompt(name: string, cb: Callback): RegisteredPrompt
  prompt(name: string, descriptionOrSchema: string | object, cb: Callback): RegisteredPrompt
  prompt(name: string, description: string, argsSchema: object, cb: Callback): RegisteredPrompt
  registerPrompt(name: string, config: { title?: string, description?: string, argsSchema?: AnySchema, icons?: object[], _meta?: object }, cb: Callback): RegisteredPrompt
  sendLoggingMessage(params: { level: LogLevel, data: unknown, logger?: string }, sessionId?: string): Promise<void>
  sendResourceListChanged(): void
  sendToolListChanged(): void
  sendPromptListChanged(): void
}

/** SDK 2.x: connect a server (or what a factory returns) to stdio. */
export declare function serveStdio<T extends { connect(transport: StdioServerTransport): Promise<void>, close(): Promise<void> }>(target: T | ((context: { era: 'legacy' | 'modern' }) => MaybePromise<T>), options?: { onerror?: (error: Error) => void }): { transport: StdioServerTransport, close(): Promise<void> } & PromiseLike<{ server: T, transport: StdioServerTransport, close(): Promise<void> }>

// -- SDK 2.x: multi-round-trip requests and JSON Schema tools ---------------------
export interface InputRequiredResult { resultType: 'input_required', inputRequests?: Record<string, { method: string, params?: object }>, requestState?: string }
export interface InputRequired {
  (spec: { inputRequests?: Record<string, { method: string, params?: object }>, requestState?: string }): InputRequiredResult
  elicit(params: { message: string, requestedSchema: object }): { method: 'elicitation/create', params: object }
  elicitUrl(params: { message: string, url: string, elicitationId?: string }): { method: 'elicitation/create', params: object }
  createMessage(params: object): { method: 'sampling/createMessage', params: object }
  listRoots(): { method: 'roots/list' }
}
export declare const inputRequired: InputRequired
export declare function isInputRequiredResult(value: unknown): value is InputRequiredResult
export type InputResponseView =
  | { kind: 'missing' }
  | { kind: 'elicit', action: 'accept' | 'decline' | 'cancel', content?: Record<string, unknown> }
  | { kind: 'roots', roots: object[] }
  | { kind: 'sampling', result: object }
export declare function inputResponse(responses: unknown, key: string): InputResponseView
export declare function acceptedContent(responses: unknown, key: string, schema?: AnySchema): Record<string, unknown> | undefined
export declare function createRequestStateCodec<T = unknown>(options: { key: string | Uint8Array, ttlSeconds?: number, bind?: (ctx: unknown) => string }): { mint(payload: T, ctx?: unknown): Promise<string>, verify(state: string, ctx?: unknown): Promise<T> }
export declare const CLIENT_CAPABILITIES_META_KEY: 'io.modelcontextprotocol/clientCapabilities'
/** A JSON Schema as a tool's input or output schema. Throws for a keyword the built-in validator does not implement. */
export declare function fromJsonSchema(schema: object): AnySchema
export declare class MissingRequiredClientCapabilityError extends Error {
  constructor(data: { requiredCapabilities: object }, message?: string)
  code: number
  data: { requiredCapabilities: object }
}
