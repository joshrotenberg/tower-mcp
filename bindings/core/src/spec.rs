//! The declarative description of a server that a language binding hands over.
//!
//! Field names are camelCase on the wire, so both bindings can build the spec
//! as a plain JSON object.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Map, Value};

fn default_version() -> String {
    "0.0.0".to_string()
}

/// A whole server.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerSpec {
    /// Server name, as reported in `serverInfo`.
    pub name: String,
    /// Server version.
    #[serde(default = "default_version")]
    pub version: String,
    /// Human-readable title.
    #[serde(default)]
    pub title: Option<String>,
    /// Instructions for the model.
    #[serde(default)]
    pub instructions: Option<String>,
    /// TTL hint on list responses, in milliseconds.
    #[serde(default)]
    pub list_ttl_ms: Option<u64>,
    /// TTL hint on read responses, in milliseconds.
    #[serde(default)]
    pub read_ttl_ms: Option<u64>,
    /// Page size for list responses.
    #[serde(default)]
    pub page_size: Option<usize>,
    /// Key for signed `requestState` tokens (multi-round-trip requests).
    #[serde(default)]
    pub request_state_key: Option<String>,
    /// Lifetime of `requestState` tokens.
    #[serde(default)]
    pub request_state_ttl_secs: Option<u64>,
    /// Tools.
    #[serde(default)]
    pub tools: Vec<ToolSpec>,
    /// Fixed-URI resources.
    #[serde(default)]
    pub resources: Vec<ResourceSpec>,
    /// Resource templates.
    #[serde(default)]
    pub templates: Vec<TemplateSpec>,
    /// Prompts.
    #[serde(default)]
    pub prompts: Vec<PromptSpec>,
    /// Handler number of the completion handler, if any.
    #[serde(default)]
    pub completion_handler: Option<u32>,
    /// HTTP transport options.
    #[serde(default)]
    pub http: HttpSpec,
    /// Server description, as reported in `serverInfo`.
    #[serde(default)]
    pub description: Option<String>,
    /// Server website, as reported in `serverInfo`.
    #[serde(default)]
    pub website_url: Option<String>,
    /// Mark the logging capability deprecated (SEP-2577): a `DeprecationInfo`
    /// object (`since`, `message`, `removeIn`, `replacement`).
    #[serde(default)]
    pub logging_deprecated: Option<Value>,
    /// Advertise MCP logging. `None` leaves it to the engine.
    #[serde(default)]
    pub logging: Option<bool>,
    /// Advertise `tools.listChanged`. `None` leaves it to the engine.
    #[serde(default)]
    pub tools_list_changed: Option<bool>,
    /// Advertise `prompts.listChanged`. `None` leaves it to the engine.
    #[serde(default)]
    pub prompts_list_changed: Option<bool>,
    /// Advertise `resources.listChanged`. `None` leaves it to the engine.
    #[serde(default)]
    pub resources_list_changed: Option<bool>,
    /// Advertise `resources.subscribe`. `None` leaves it to the engine.
    #[serde(default)]
    pub resource_subscriptions: Option<bool>,
    /// Protocol extensions to declare: identifier to settings object.
    #[serde(default)]
    pub extensions: Map<String, Value>,
    /// Skills (SEP-2640) defined inline.
    #[serde(default)]
    pub skills: Vec<SkillSpec>,
    /// Directories to load skills from.
    #[serde(default)]
    pub skill_dirs: Vec<String>,
    /// Serve `resources/directory/read` for skills.
    #[serde(default)]
    pub skills_directory_read: Option<bool>,
    /// Over stdio, let handlers send requests to the client (sampling,
    /// elicitation, roots) by serving with the engine's two-way transport.
    /// Off unless set to `true`: that transport dispatches every request as
    /// it is read, so a client that pipelines requests behind `initialize`
    /// can be told the session is not initialized yet.
    #[serde(default)]
    pub stdio_client_requests: Option<bool>,
    /// Allow tools, prompts and resources to be added and removed while
    /// serving (see `Server::dynamic`).
    #[serde(default)]
    pub dynamic: bool,
    /// Answer a call of an unknown tool with a tool result marked `isError`
    /// carrying this text (`{name}` is replaced by the tool name) instead of
    /// the engine's JSON-RPC `-32602`. For servers ported from frameworks
    /// that answer this way.
    #[serde(default)]
    pub unknown_tool_result: Option<String>,
    /// List tools, resources, templates and prompts in the order the spec
    /// gives them instead of the engine's order by name. For servers ported
    /// from frameworks that list in registration order.
    #[serde(default)]
    pub registration_order: bool,
    /// Answer `tools/call` whose `arguments` is neither an object nor absent
    /// with JSON-RPC `-32602` and this message, before any handler runs.
    #[serde(default)]
    pub invalid_arguments_error: Option<String>,
    /// Give every JSON-RPC error that answers `resources/read` or
    /// `prompts/get` this code, and no `data`.
    #[serde(default)]
    pub read_error_code: Option<i32>,
    /// Answer `resources/read` of a URI nothing serves with this code (and no
    /// `data`) instead of the engine's. Wins over `readErrorCode` for that
    /// one answer.
    #[serde(default)]
    pub unknown_resource_code: Option<i32>,
    /// Answer `prompts/get` of a name nothing serves with this code (and no
    /// `data`) instead of the engine's. Wins over `readErrorCode` for that
    /// one answer.
    #[serde(default)]
    pub unknown_prompt_code: Option<i32>,
    /// The `data` member of the `invalidArgumentsError` answer; none when
    /// absent (the Python frameworks send `""`).
    #[serde(default)]
    pub invalid_arguments_data: Option<Value>,
    /// Write `"isError": false` in every successful `tools/call` result,
    /// where the engine leaves the member out. The Python frameworks
    /// serialize the default.
    #[serde(default)]
    pub explicit_is_error_false: bool,
    /// The message for `resources/read` of a URI nothing serves, instead of
    /// the engine's `Resource not found: <uri>`. `{uri}` stands for the URI
    /// and `{uri:repr}` for the URI as Python's `repr` writes a string.
    #[serde(default)]
    pub unknown_resource_message: Option<String>,
    /// Whether that answer carries the engine's `data` (`{"uri": ...}`).
    /// Absent: as before, kept unless `unknownResourceCode` or
    /// `readErrorCode` changes the code.
    #[serde(default)]
    pub unknown_resource_data: Option<bool>,
    /// The message for `prompts/get` of a name nothing serves, instead of
    /// the engine's `Prompt not found: <name>`. `{name}` stands for the name,
    /// `{name:repr}` for the name as Python's `repr` writes a string.
    #[serde(default)]
    pub unknown_prompt_message: Option<String>,
    /// The message for `prompts/get` without an argument the prompt requires.
    /// `{name}` (or `{name:repr}`) is the prompt, `{names}` the missing arguments joined with
    /// `, `, and `{names:repr}` the same with each name quoted as Python's
    /// `repr` does (`'a', 'b'`), for the frameworks that print a set.
    #[serde(default)]
    pub missing_prompt_arguments_message: Option<String>,
    /// The code of that answer instead of the engine's `-32602`; wins over
    /// `readErrorCode`. As with the other codes, the answer then has no `data`.
    #[serde(default)]
    pub missing_prompt_arguments_code: Option<i32>,
    /// Whether that answer carries the engine's `data`
    /// (`{"missingArguments": [...]}`). Absent: kept unless the code changes.
    #[serde(default)]
    pub missing_prompt_arguments_data: Option<bool>,
    /// Advertise `capabilities.experimental` with these entries.
    #[serde(default)]
    pub experimental_capabilities: Option<std::collections::HashMap<String, serde_json::Value>>,
    /// With `registrationOrder`: the order itself, for a binding that hands
    /// its registrations over through the dynamic registries and so leaves
    /// the lists of the spec empty. Absent kinds use the spec's own lists.
    #[serde(default)]
    pub list_order: Option<ListOrderSpec>,
    /// With `dynamic`: which registries to attach (`"tools"`, `"resources"`,
    /// `"prompts"`). An attached registry advertises its capability even
    /// while it is empty, so a server that only ever has tools names only
    /// `"tools"`. Absent attaches all of them.
    #[serde(default)]
    pub dynamic_kinds: Option<Vec<String>>,
    /// Server icons, as reported in `serverInfo` (wire shape: `src`,
    /// `mimeType`, `sizes`, `theme`).
    #[serde(default)]
    pub icons: Option<Vec<Value>>,
    /// Tools left out of `tools/list` while staying callable by name. For
    /// servers ported from frameworks whose tool-search transforms list a
    /// search tool and a call proxy in place of the whole catalog. The
    /// names are taken out of each page after the engine has cut it, so
    /// with `pageSize` a page can come back shorter.
    #[serde(default)]
    pub unlisted_tools: Option<Vec<String>>,
    /// URI templates to show in `resources/templates/list` in place of the
    /// registered ones: registered template to listed template. For
    /// frameworks whose template syntax differs from the engine's, such as
    /// FastMCP's `{path*}` for a variable that spans slashes (`{+path}` here).
    #[serde(default)]
    pub listed_templates: Option<std::collections::HashMap<String, String>>,
    /// With `stdioClientRequests`: hold input that follows an `initialize`
    /// request until that request has been answered, as the one-way stdio
    /// transport does, so a client that writes its requests in one go is
    /// served in order. Stdin is then read through tokio's blocking handle.
    #[serde(default)]
    pub stdio_handshake_barrier: bool,
    /// Over stdio (either transport): pass a request on to the transport only
    /// once the request read before it has been handed to the host
    /// (`stdio_dispatched`) or answered, so that handlers start in the order
    /// their requests arrived, as they do in the official SDKs. The stdio
    /// transports run every request on a task of its own, and two requests
    /// written back to back can otherwise reach the host either way round.
    /// For a host that reports each call with `stdio_dispatched`; without
    /// those reports every request would wait for the bound.
    #[serde(default)]
    pub stdio_ordered_dispatch: bool,
    /// Write the whole numbers of a progress notification without a
    /// fraction (`5`, not `5.0`) wherever the engine writes them: what a
    /// server in JavaScript sends, where a number has no other form.
    #[serde(default)]
    pub js_numbers: bool,
    /// Hand whole requests to one tool handler instead of the engine's own
    /// tables (see [`RawMethodsSpec`]). For a binding that offers another
    /// framework's low-level "one handler per method" API.
    #[serde(default)]
    pub raw_methods: Option<RawMethodsSpec>,
    /// Some tool sets `rpcErrors`. Needed only by a binding that registers
    /// its tools through the dynamic registries, where the spec's own list
    /// does not show it.
    #[serde(default)]
    pub tool_rpc_errors: bool,
    /// Answer `initialize` as a server that knows only these protocol
    /// versions does: the version the client asked for if it is listed, else
    /// the first one. For servers ported from an SDK release that predates
    /// the versions the engine speaks. Only the answer changes: the engine
    /// keeps the revision it negotiated itself for the rest of the session.
    #[serde(default)]
    pub handshake_versions: Option<Vec<String>>,
}

/// Requests answered by the language side as a whole.
///
/// A request whose method is in `methods` is passed to the tool named `tool`
/// (which the spec must also register, with `rpcErrors`) as the arguments
/// `{"method": ..., "params": ...}`. That handler returns a tool result whose
/// `structuredContent` is the result object of the request, or fails with a
/// JSON-RPC error, which then is the request's error. Progress, logging,
/// cancellation and client requests work as in any tool handler.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawMethodsSpec {
    /// Name of the tool that receives the requests. Never listed or callable
    /// by a client when `tools/list` and `tools/call` are among `methods`.
    pub tool: String,
    /// Any of `tools/list`, `tools/call`, `resources/list`,
    /// `resources/templates/list`, `resources/read`, `prompts/list`,
    /// `prompts/get`, `completion/complete`, `resources/subscribe`,
    /// `resources/unsubscribe` (the handler then keeps the subscriptions, the
    /// engine does not). Also `initialize`: the engine
    /// still does the handshake, then the handler is called with the
    /// request and the result it returns replaces the engine's answer. And
    /// `notifications/initialized`: the handler is called once (its result
    /// is dropped) before the first request that follows a handshake.
    pub methods: Vec<String>,
    /// Send what the handler returns as it is, instead of making it the
    /// engine's typed result first (which refuses a result with a member
    /// missing and drops the members it does not know). For a framework that
    /// does not check what its handlers return. The handler then returns the
    /// result of the request as the `result` member of `structuredContent`:
    /// any JSON value; without the member the result is `null`.
    #[serde(default)]
    pub verbatim: bool,
}

/// Keys in listing order, per kind (see [`ServerSpec::list_order`]).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListOrderSpec {
    /// Tool names.
    #[serde(default)]
    pub tools: Option<Vec<String>>,
    /// Resource URIs.
    #[serde(default)]
    pub resources: Option<Vec<String>>,
    /// URI templates.
    #[serde(default)]
    pub templates: Option<Vec<String>>,
    /// Prompt names.
    #[serde(default)]
    pub prompts: Option<Vec<String>>,
}

/// One skill: a `SKILL.md` and its supporting files.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillSpec {
    /// Path under the `skill://` root, for example `acme/billing/refunds`.
    pub path: String,
    /// Contents of `SKILL.md`.
    #[serde(default)]
    pub skill_md: Option<String>,
    /// Supporting files by path relative to the skill.
    #[serde(default)]
    pub files: BTreeMap<String, SkillFileSpec>,
    /// Serve the skill without listing it in `skills/list`.
    #[serde(default)]
    pub unlisted: bool,
}

/// One file of a skill: text, or an object for bytes or an explicit MIME type.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum SkillFileSpec {
    /// UTF-8 text.
    Text(String),
    /// Text or base64 bytes, with an optional MIME type.
    #[serde(rename_all = "camelCase")]
    Full {
        /// UTF-8 contents.
        #[serde(default)]
        text: Option<String>,
        /// Base64 contents, when the file is not text.
        #[serde(default)]
        base64: Option<String>,
        /// MIME type; inferred when absent.
        #[serde(default)]
        mime_type: Option<String>,
    },
}

/// One tool.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolSpec {
    /// Tool name.
    pub name: String,
    /// Handler number in the language side's tool table.
    pub handler: u32,
    /// Title.
    #[serde(default)]
    pub title: Option<String>,
    /// Description.
    #[serde(default)]
    pub description: Option<String>,
    /// JSON Schema of the arguments, generated in the user's language.
    #[serde(default)]
    pub input_schema: Option<Value>,
    /// JSON Schema of `structuredContent`.
    #[serde(default)]
    pub output_schema: Option<Value>,
    /// `ToolAnnotations` in wire shape.
    #[serde(default)]
    pub annotations: Option<Value>,
    /// `_meta` for the tool definition.
    #[serde(default)]
    pub meta: Option<Map<String, Value>>,
    /// Members of `annotations` beyond the ones the protocol names
    /// (`category`, ...), listed with the tool as the SDKs list them. For
    /// tools in the spec; a tool added while serving is listed without them.
    #[serde(default)]
    pub annotations_extra: Option<Map<String, Value>>,
    /// The handler may return an input-required result.
    #[serde(default)]
    pub mrtr: bool,
    /// Do not validate arguments against the schema in the engine.
    #[serde(default)]
    pub skip_input_validation: bool,
    /// Do not validate `structuredContent` against the output schema.
    #[serde(default)]
    pub skip_output_validation: bool,
    /// Task support: `"forbidden"`, `"optional"` or `"required"`.
    #[serde(default)]
    pub task_support: Option<String>,
    /// `ClientCapabilities` the caller must declare for this tool to run.
    #[serde(default)]
    pub required_client_capabilities: Option<Value>,
    /// Answer with the JSON-RPC error itself when the handler fails with one,
    /// instead of the tool result marked `isError` that the engine makes of
    /// every tool failure.
    #[serde(default)]
    pub rpc_errors: bool,
}

/// One fixed-URI resource.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceSpec {
    /// Resource URI.
    pub uri: String,
    /// Handler number in the resource table.
    pub handler: u32,
    /// Name.
    #[serde(default)]
    pub name: Option<String>,
    /// Title.
    #[serde(default)]
    pub title: Option<String>,
    /// Description.
    #[serde(default)]
    pub description: Option<String>,
    /// MIME type.
    #[serde(default)]
    pub mime_type: Option<String>,
    /// Size in bytes.
    #[serde(default)]
    pub size: Option<u64>,
    /// Content annotations in wire shape.
    #[serde(default)]
    pub annotations: Option<Value>,
    /// `_meta` for the definition.
    #[serde(default)]
    pub meta: Option<Map<String, Value>>,
}

/// One resource template.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateSpec {
    /// RFC 6570 URI template.
    pub uri_template: String,
    /// Handler number in the template table.
    pub handler: u32,
    /// Name.
    #[serde(default)]
    pub name: Option<String>,
    /// Title.
    #[serde(default)]
    pub title: Option<String>,
    /// Description.
    #[serde(default)]
    pub description: Option<String>,
    /// MIME type.
    #[serde(default)]
    pub mime_type: Option<String>,
    /// Content annotations in wire shape.
    #[serde(default)]
    pub annotations: Option<Value>,
    /// `_meta` for the definition.
    #[serde(default)]
    pub meta: Option<Map<String, Value>>,
}

/// One prompt.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptSpec {
    /// Prompt name.
    pub name: String,
    /// Handler number in the prompt table.
    pub handler: u32,
    /// Title.
    #[serde(default)]
    pub title: Option<String>,
    /// Description.
    #[serde(default)]
    pub description: Option<String>,
    /// `PromptArgument` objects in wire shape.
    #[serde(default)]
    pub arguments: Vec<Value>,
    /// `_meta` for the definition.
    #[serde(default)]
    pub meta: Option<Map<String, Value>>,
}

fn default_host() -> String {
    "127.0.0.1".to_string()
}

fn default_port() -> u16 {
    8000
}

fn default_path() -> String {
    "/mcp".to_string()
}

/// Streamable HTTP options.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpSpec {
    /// Interface to bind.
    #[serde(default = "default_host")]
    pub host: String,
    /// Port to bind; 0 picks a free one.
    #[serde(default = "default_port")]
    pub port: u16,
    /// Path of the MCP endpoint.
    #[serde(default = "default_path")]
    pub path: String,
    /// Allow server-to-client requests (sampling, elicitation) over HTTP.
    #[serde(default)]
    pub sampling: bool,
    /// Answer POSTs with SSE (`true`) or plain JSON where possible (`false`).
    #[serde(default)]
    pub sse_responses: Option<bool>,
    /// Write a call's progress and log notifications on its own POST response
    /// (SSE), as FastMCP and the official SDKs do. On unless `false`, which
    /// leaves them to the session's GET stream, as the engine has it.
    #[serde(default)]
    pub post_notifications: Option<bool>,
    /// Turn off `Origin` validation.
    #[serde(default)]
    pub disable_origin_validation: bool,
    /// Turn off `Host` validation.
    #[serde(default)]
    pub disable_host_validation: bool,
    /// Extra allowed origins.
    #[serde(default)]
    pub allowed_origins: Vec<String>,
    /// Extra allowed hosts.
    #[serde(default)]
    pub allowed_hosts: Vec<String>,
    /// Largest accepted request body.
    #[serde(default)]
    pub max_body_size: Option<usize>,
    /// Session idle lifetime.
    #[serde(default)]
    pub session_ttl_secs: Option<u64>,
    /// Cap on open sessions.
    #[serde(default)]
    pub max_sessions: Option<usize>,
    /// Protocol versions to serve; empty serves every version the engine has.
    #[serde(default)]
    pub protocol_versions: Vec<String>,
    /// Headers added to every HTTP response.
    #[serde(default)]
    pub response_headers: BTreeMap<String, String>,
    /// Who may call the server: static bearer tokens or API keys, JWTs, or an
    /// OAuth 2.1 protected resource. Absent means no authentication. See
    /// [`AuthSpec`](crate::auth::AuthSpec).
    #[serde(default)]
    pub auth: Option<crate::auth::AuthSpec>,
}

impl Default for HttpSpec {
    fn default() -> Self {
        Self {
            host: default_host(),
            port: default_port(),
            path: default_path(),
            sampling: false,
            sse_responses: None,
            post_notifications: None,
            disable_origin_validation: false,
            disable_host_validation: false,
            allowed_origins: Vec::new(),
            allowed_hosts: Vec::new(),
            max_body_size: None,
            session_ttl_secs: None,
            max_sessions: None,
            protocol_versions: Vec::new(),
            response_headers: BTreeMap::new(),
            auth: None,
        }
    }
}
