//! The declarative description of a server that a language binding hands over.
//!
//! Field names are camelCase on the wire, so both bindings can build the spec
//! as a plain JSON object.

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
    /// The handler may return an input-required result.
    #[serde(default)]
    pub mrtr: bool,
    /// Do not validate arguments against the schema in the engine.
    #[serde(default)]
    pub skip_input_validation: bool,
    /// Do not validate `structuredContent` against the output schema.
    #[serde(default)]
    pub skip_output_validation: bool,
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
}

impl Default for HttpSpec {
    fn default() -> Self {
        Self {
            host: default_host(),
            port: default_port(),
            path: default_path(),
            sampling: false,
            sse_responses: None,
            disable_origin_validation: false,
            disable_host_validation: false,
            allowed_origins: Vec::new(),
            allowed_hosts: Vec::new(),
            max_body_size: None,
            session_ttl_secs: None,
            max_sessions: None,
        }
    }
}
