//! Shared host for the tower-mcp language bindings.
//!
//! The Python and Node packages are thin: each turns the user's decorators
//! into one [`ServerSpec`] (plain data) and one [`Host`] (a way to run handler
//! number `n` in that language). Everything else is here and is the same for
//! both languages: the spec becomes an [`McpRouter`], the engine's transports
//! serve it, and the engine owns the socket, protocol, JSON, sessions,
//! streaming and auth.
//!
//! The shape follows `examples/lua-tools` and the `guides::local_runtime`
//! guide: handlers given to tower-mcp hold only an `Arc<dyn Host>`, so their
//! futures are `Send` whatever the foreign runtime needs.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use tower_mcp::extract::{Context, RawArgs, State};
use tower_mcp::protocol::{
    CompleteParams, GetPromptResult, InputRequiredResult, PromptArgument, ReadResourceResult,
    ToolAnnotations,
};
use tower_mcp::{
    CallToolResult, CompleteResult, Error, HttpTransport, JsonRpcError, McpRouter, PromptBuilder,
    RequestContext, RequestOutcome, ResourceBuilder, ResourceTemplateBuilder, StdioTransport,
    ToolBuilder,
};

pub use tower_mcp;

mod annotations_extra;
pub mod auth;
pub mod compat;
pub mod ctx;
pub mod dynamic;
pub mod notify;
mod post_stream;
mod progress_numbers;
pub mod spec;
mod stdio_gate;

pub use dynamic::Dynamic;
pub use notify::Notifier;
pub use stdio_gate::dispatched as stdio_dispatched;

pub use spec::*;

/// A boxed, sendable future.
pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

/// What kind of handler an [`Invocation`] is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `tools/call`. `args` is the `arguments` object.
    Tool,
    /// `resources/read` of a fixed URI. `args` is `{"uri": ...}`.
    Resource,
    /// `resources/read` matched by a template. `args` is `{"uri": ..., "params": {...}}`.
    Template,
    /// `prompts/get`. `args` is the string-to-string arguments object.
    Prompt,
    /// `completion/complete`. `args` is the request params.
    Completion,
}

/// One call into the foreign language.
pub struct Invocation {
    /// Which table the handler is in.
    pub kind: Kind,
    /// The handler's number, as the language side gave it in the spec.
    pub handler: u32,
    /// Arguments; the shape depends on [`Kind`].
    pub args: Value,
    /// The request's context: progress, logging, cancellation, client requests.
    pub ctx: RequestContext,
}

/// What a handler produced.
#[derive(Debug)]
pub enum Output {
    /// Plain text: a text content block, a text resource, or one user message.
    Text(String),
    /// A JSON value for a tool: `structuredContent`, plus the same JSON as text.
    Structured(Value),
    /// The whole result object, already in wire shape (`CallToolResult`,
    /// `ReadResourceResult`, `GetPromptResult` or `CompleteResult`).
    Raw(Value),
    /// An `InputRequiredResult` (2026-07-28 multi-round-trip requests).
    InputRequired(Value),
}

/// How a handler failed.
#[derive(Debug)]
pub enum Failure {
    /// The handler raised. For a tool this is a result with `isError: true`;
    /// for anything else it is an internal JSON-RPC error.
    Raised(String),
    /// A JSON-RPC error with an explicit code.
    Rpc {
        /// JSON-RPC error code.
        code: i32,
        /// Message.
        message: String,
        /// Optional `data`.
        data: Option<Value>,
    },
}

impl Failure {
    fn into_error(self) -> Error {
        match self {
            Failure::Raised(message) => Error::internal(message),
            Failure::Rpc {
                code,
                message,
                data,
            } => Error::JsonRpc(JsonRpcError {
                code,
                message,
                data,
            }),
        }
    }
}

/// The foreign runtime: runs handler `n` and reports what it returned.
pub trait Host: Send + Sync + 'static {
    /// Run one handler. The future must be `Send`; a runtime that is not
    /// (asyncio, the Node loop) hands the work over a channel or a
    /// thread-safe function and awaits the reply here.
    fn invoke(&self, call: Invocation) -> BoxFuture<Result<Output, Failure>>;
}

pub(crate) type HostRef = Arc<dyn Host>;

/// Why a spec could not be turned into a server.
#[derive(Debug)]
pub struct BuildError(pub String);

impl std::fmt::Display for BuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for BuildError {}

pub(crate) fn bad(what: impl std::fmt::Display) -> BuildError {
    BuildError(what.to_string())
}

fn tool_output(output: Output) -> Result<RequestOutcome<CallToolResult>, Error> {
    Ok(match output {
        Output::Text(text) => RequestOutcome::Complete(CallToolResult::text(text)),
        Output::Structured(value) => RequestOutcome::Complete(CallToolResult::json(value)),
        Output::Raw(value) => {
            RequestOutcome::Complete(serde_json::from_value(value).map_err(|e| {
                Error::internal(format!("handler returned a malformed tool result: {e}"))
            })?)
        }
        Output::InputRequired(value) => RequestOutcome::input_required(input_required(value)?),
    })
}

fn input_required(value: Value) -> Result<InputRequiredResult, Error> {
    serde_json::from_value(value).map_err(|e| {
        Error::internal(format!(
            "handler returned a malformed inputRequired result: {e}"
        ))
    })
}

pub(crate) fn build_tool(spec: &ToolSpec, host: &HostRef) -> Result<tower_mcp::Tool, BuildError> {
    let mut b = ToolBuilder::try_new(&spec.name).map_err(bad)?;
    if let Some(title) = &spec.title {
        b = b.title(title);
    }
    if let Some(description) = &spec.description {
        b = b.description(description);
    }
    if let Some(schema) = &spec.input_schema {
        tower_mcp::check_schema(schema).map_err(|e| {
            bad(format!(
                "tool {}: inputSchema is not a valid schema {e}",
                spec.name
            ))
        })?;
        b = b.input_schema(schema.clone());
    } else {
        b = b.input_schema(json!({"type": "object", "properties": {}}));
    }
    if let Some(schema) = &spec.output_schema {
        b = b.output_schema(schema.clone());
    }
    if let Some(annotations) = &spec.annotations {
        let annotations: ToolAnnotations = serde_json::from_value(annotations.clone())
            .map_err(|e| bad(format!("tool {}: annotations: {e}", spec.name)))?;
        b = b.annotations(annotations);
    }
    if spec.skip_input_validation {
        b = b.skip_input_validation();
    }
    if spec.skip_output_validation {
        b = b.skip_output_validation();
    }
    if let Some(mode) = &spec.task_support {
        b = b.task_support(
            serde_json::from_value(Value::String(mode.clone()))
                .map_err(|e| bad(format!("tool {}: taskSupport: {e}", spec.name)))?,
        );
    }
    let handler = spec.handler;
    let rpc_errors = spec.rpc_errors;
    let tool = if spec.mrtr {
        let host = Arc::clone(host);
        b.mrtr_handler::<Value, _, _>(move |ctx: RequestContext, args: Value| {
            let host = Arc::clone(&host);
            async move {
                let call = Invocation {
                    kind: Kind::Tool,
                    handler,
                    args,
                    ctx,
                };
                match host.invoke(call).await {
                    Ok(output) => tool_output(output),
                    Err(Failure::Raised(message)) => {
                        Ok(RequestOutcome::Complete(CallToolResult::error(message)))
                    }
                    Err(Failure::Rpc {
                        code,
                        message,
                        data,
                    }) if rpc_errors => Ok(RequestOutcome::Complete(compat::rpc_error_result(
                        code,
                        &message,
                        data.as_ref(),
                    ))),
                    Err(failure) => Err(failure.into_error()),
                }
            }
        })
        .build()
    } else {
        b.extractor_handler(
            Arc::clone(host),
            move |State(host): State<HostRef>, ctx: Context, RawArgs(args): RawArgs| async move {
                match host
                    .invoke(Invocation {
                        kind: Kind::Tool,
                        handler,
                        args,
                        ctx: ctx.into_inner(),
                    })
                    .await
                {
                    Ok(Output::Text(text)) => Ok(CallToolResult::text(text)),
                    Ok(Output::Structured(value)) => Ok(CallToolResult::json(value)),
                    Ok(Output::Raw(value)) => serde_json::from_value(value).map_err(|e| {
                        Error::internal(format!("handler returned a malformed tool result: {e}"))
                    }),
                    Ok(Output::InputRequired(_)) => Err(Error::internal(
                        "this tool returned inputRequired but was not registered with mrtr=True",
                    )),
                    Err(Failure::Raised(message)) => Ok(CallToolResult::error(message)),
                    Err(Failure::Rpc {
                        code,
                        message,
                        data,
                    }) if rpc_errors => Ok(compat::rpc_error_result(code, &message, data.as_ref())),
                    Err(failure) => Err(failure.into_error()),
                }
            },
        )
        .build()
    };
    let tool = match &spec.required_client_capabilities {
        Some(required) => tool.require_client_capabilities(
            serde_json::from_value(required.clone()).map_err(|e| {
                bad(format!(
                    "tool {}: requiredClientCapabilities: {e}",
                    spec.name
                ))
            })?,
        ),
        None => tool,
    };
    match &spec.meta {
        Some(meta) => tool.with_meta(Value::Object(meta.clone())).map_err(bad),
        None => Ok(tool),
    }
}

fn read_output(
    output: Output,
    uri: &str,
    mime: Option<&str>,
) -> Result<RequestOutcome<ReadResourceResult>, Error> {
    Ok(match output {
        Output::Text(text) => RequestOutcome::Complete(match mime {
            Some(mime) => ReadResourceResult::text_with_mime(uri, text, mime),
            None => ReadResourceResult::text(uri, text),
        }),
        Output::Structured(value) => RequestOutcome::Complete(ReadResourceResult::text_with_mime(
            uri,
            value.to_string(),
            mime.unwrap_or("application/json"),
        )),
        Output::Raw(value) => {
            RequestOutcome::Complete(serde_json::from_value(value).map_err(|e| {
                Error::internal(format!("handler returned a malformed resource result: {e}"))
            })?)
        }
        Output::InputRequired(value) => RequestOutcome::input_required(input_required(value)?),
    })
}

pub(crate) fn build_resource(
    spec: &ResourceSpec,
    host: &HostRef,
) -> Result<tower_mcp::Resource, BuildError> {
    let mut b = ResourceBuilder::new(&spec.uri);
    if let Some(name) = &spec.name {
        b = b.name(name);
    }
    if let Some(title) = &spec.title {
        b = b.title(title);
    }
    if let Some(description) = &spec.description {
        b = b.description(description);
    }
    if let Some(mime) = &spec.mime_type {
        b = b.mime_type(mime);
    }
    if let Some(size) = spec.size {
        b = b.size(size);
    }
    if let Some(annotations) = &spec.annotations {
        b = b.annotations(
            serde_json::from_value(annotations.clone())
                .map_err(|e| bad(format!("resource {}: annotations: {e}", spec.uri)))?,
        );
    }
    let (host, handler, uri, mime) = (
        Arc::clone(host),
        spec.handler,
        spec.uri.clone(),
        spec.mime_type.clone(),
    );
    let resource = b
        .mrtr_handler(move |ctx: RequestContext| {
            let (host, uri, mime) = (Arc::clone(&host), uri.clone(), mime.clone());
            async move {
                let output = host
                    .invoke(Invocation {
                        kind: Kind::Resource,
                        handler,
                        args: json!({ "uri": uri }),
                        ctx,
                    })
                    .await
                    .map_err(Failure::into_error)?;
                read_output(output, &uri, mime.as_deref())
            }
        })
        .build();
    match &spec.meta {
        Some(meta) => resource.with_meta(Value::Object(meta.clone())).map_err(bad),
        None => Ok(resource),
    }
}

pub(crate) fn build_template(
    spec: &TemplateSpec,
    host: &HostRef,
) -> Result<tower_mcp::ResourceTemplate, BuildError> {
    let mut b = ResourceTemplateBuilder::new(&spec.uri_template);
    if let Some(name) = &spec.name {
        b = b.name(name);
    }
    if let Some(title) = &spec.title {
        b = b.title(title);
    }
    if let Some(description) = &spec.description {
        b = b.description(description);
    }
    if let Some(mime) = &spec.mime_type {
        b = b.mime_type(mime);
    }
    if let Some(annotations) = &spec.annotations {
        b = b.annotations(
            serde_json::from_value(annotations.clone())
                .map_err(|e| bad(format!("template {}: annotations: {e}", spec.uri_template)))?,
        );
    }
    let (host, handler, mime) = (Arc::clone(host), spec.handler, spec.mime_type.clone());
    let template = b.mrtr_handler(
        move |ctx: RequestContext, uri: String, params: HashMap<String, String>| {
            let (host, mime) = (Arc::clone(&host), mime.clone());
            async move {
                let output = host
                    .invoke(Invocation {
                        kind: Kind::Template,
                        handler,
                        args: json!({ "uri": uri, "params": params }),
                        ctx,
                    })
                    .await
                    .map_err(Failure::into_error)?;
                read_output(output, &uri, mime.as_deref())
            }
        },
    );
    match &spec.meta {
        Some(meta) => template.with_meta(Value::Object(meta.clone())).map_err(bad),
        None => Ok(template),
    }
}

fn prompt_result(value: Value) -> Result<GetPromptResult, Error> {
    serde_json::from_value(value)
        .map_err(|e| Error::internal(format!("handler returned a malformed prompt result: {e}")))
}

pub(crate) fn build_prompt(
    spec: &PromptSpec,
    host: &HostRef,
) -> Result<tower_mcp::Prompt, BuildError> {
    let mut b = PromptBuilder::new(&spec.name);
    if let Some(title) = &spec.title {
        b = b.title(title);
    }
    if let Some(description) = &spec.description {
        b = b.description(description);
    }
    for argument in &spec.arguments {
        let argument: PromptArgument = serde_json::from_value(argument.clone())
            .map_err(|e| bad(format!("prompt {}: argument: {e}", spec.name)))?;
        b = b.argument(argument);
    }
    let (host, handler, description) = (Arc::clone(host), spec.handler, spec.description.clone());
    let prompt = b
        .mrtr_handler(move |ctx: RequestContext, args: HashMap<String, String>| {
            let (host, description) = (Arc::clone(&host), description.clone());
            async move {
                let args = Value::Object(
                    args.into_iter()
                        .map(|(k, v)| (k, Value::String(v)))
                        .collect::<Map<_, _>>(),
                );
                let output = host
                    .invoke(Invocation {
                        kind: Kind::Prompt,
                        handler,
                        args,
                        ctx,
                    })
                    .await
                    .map_err(Failure::into_error)?;
                Ok(match output {
                    Output::Text(text) => RequestOutcome::Complete(prompt_result(json!({
                        "description": description,
                        "messages": [{"role": "user", "content": {"type": "text", "text": text}}],
                    }))?),
                    Output::Raw(value) | Output::Structured(value) => {
                        RequestOutcome::Complete(prompt_result(value)?)
                    }
                    Output::InputRequired(value) => {
                        RequestOutcome::input_required(input_required(value)?)
                    }
                })
            }
        })
        .build();
    Ok(prompt)
}

/// A server built from a spec, ready to serve.
pub struct Server {
    /// The router, for embedders that want to serve it themselves.
    pub router: McpRouter,
    spec: ServerSpec,
    dynamic: Option<Dynamic>,
    notifier: Notifier,
}

fn skill_set(spec: &ServerSpec) -> Result<Option<tower_mcp::SkillSet>, BuildError> {
    if spec.skills.is_empty() && spec.skill_dirs.is_empty() {
        return Ok(None);
    }
    let mut set = tower_mcp::SkillSet::new();
    for dir in &spec.skill_dirs {
        set = set
            .load_dir(dir)
            .map_err(|e| bad(format!("skills directory {dir}: {e}")))?;
    }
    for skill in &spec.skills {
        let mut b = tower_mcp::SkillBuilder::new(&skill.path);
        if let Some(md) = &skill.skill_md {
            b = b.skill_md(md.as_bytes());
        }
        for (path, file) in &skill.files {
            let (bytes, mime) = match file {
                SkillFileSpec::Text(text) => (text.as_bytes().to_vec(), None),
                SkillFileSpec::Full {
                    text,
                    base64,
                    mime_type,
                } => {
                    let bytes = match (text, base64) {
                        (Some(text), _) => text.as_bytes().to_vec(),
                        (None, Some(encoded)) => {
                            use base64::Engine;
                            base64::engine::general_purpose::STANDARD
                                .decode(encoded)
                                .map_err(|e| {
                                    bad(format!("skill {}: file {path}: base64: {e}", skill.path))
                                })?
                        }
                        (None, None) => Vec::new(),
                    };
                    (bytes, mime_type.clone())
                }
            };
            b = match mime {
                Some(mime) => b.file_with_mime_type(path, bytes, mime),
                None => b.file(path, bytes),
            };
        }
        if skill.unlisted {
            b = b.unlisted();
        }
        set = set
            .skill(b)
            .map_err(|e| bad(format!("skill {}: {e}", skill.path)))?;
    }
    if let Some(enabled) = spec.skills_directory_read {
        set = set.directory_read(enabled);
    }
    Ok(Some(set))
}

impl Server {
    /// Turn a spec and a host into a router.
    pub fn build(spec: ServerSpec, host: Arc<dyn Host>) -> Result<Self, BuildError> {
        auth::validate(&spec.http)?;
        let mut router = McpRouter::new().server_info(&spec.name, &spec.version);
        if let Some(title) = &spec.title {
            router = router.server_title(title);
        }
        if let Some(instructions) = &spec.instructions {
            router = router.instructions(instructions);
        }
        if let Some(ms) = spec.list_ttl_ms {
            router = router.list_ttl(ms);
        }
        if let Some(ms) = spec.read_ttl_ms {
            router = router.read_ttl(ms);
        }
        if let Some(size) = spec.page_size {
            router = router.page_size(size);
        }
        if let Some(description) = &spec.description {
            router = router.server_description(description);
        }
        if let Some(url) = &spec.website_url {
            router = router.server_website_url(url);
        }
        if let Some(icons) = &spec.icons {
            let icons = icons
                .iter()
                .map(|icon| serde_json::from_value(icon.clone()))
                .collect::<Result<Vec<tower_mcp::protocol::ToolIcon>, _>>()
                .map_err(|e| bad(format!("icons: {e}")))?;
            router = router.server_icons(icons);
        }
        if let Some(info) = &spec.logging_deprecated {
            router = router.logging_deprecated(
                serde_json::from_value(info.clone())
                    .map_err(|e| bad(format!("loggingDeprecated: {e}")))?,
            );
        }
        if let Some(advertise) = spec.logging {
            router = router.mcp_logging(advertise);
        }
        if let Some(advertise) = spec.tools_list_changed {
            router = router.tools_list_changed(advertise);
        }
        if let Some(advertise) = spec.prompts_list_changed {
            router = router.prompts_list_changed(advertise);
        }
        if let Some(advertise) = spec.resources_list_changed {
            router = router.resources_list_changed(advertise);
        }
        if let Some(advertise) = spec.resource_subscriptions {
            router = router.resource_subscriptions(advertise);
        }
        for (identifier, settings) in &spec.extensions {
            router = router.with_protocol_extension(
                tower_mcp::ExtensionDeclaration::new(identifier, settings)
                    .map_err(|e| bad(format!("extension {identifier}: {e}")))?,
            );
        }
        if let Some(key) = &spec.request_state_key {
            let codec = tower_mcp::RequestStateCodec::new(
                key.as_bytes(),
                Duration::from_secs(spec.request_state_ttl_secs.unwrap_or(300)),
            )
            .map_err(bad)?;
            router = router.with_extension(codec);
        }
        for tool in &spec.tools {
            router = router.tool(build_tool(tool, &host)?);
        }
        for resource in &spec.resources {
            router = router.resource(build_resource(resource, &host)?);
        }
        for template in &spec.templates {
            router = router.resource_template(build_template(template, &host)?);
        }
        for prompt in &spec.prompts {
            router = router.prompt(build_prompt(prompt, &host)?);
        }
        if let Some(handler) = spec.completion_handler {
            let host = Arc::clone(&host);
            router = router.completion_handler_with_context(
                move |ctx: RequestContext, params: CompleteParams| {
                    let host = Arc::clone(&host);
                    async move {
                        let args = serde_json::to_value(&params)?;
                        let output = host
                            .invoke(Invocation {
                                kind: Kind::Completion,
                                handler,
                                args,
                                ctx,
                            })
                            .await
                            .map_err(Failure::into_error)?;
                        match output {
                            Output::Raw(value) | Output::Structured(value) => {
                                let result: CompleteResult = serde_json::from_value(value)
                                    .map_err(|e| {
                                        Error::internal(format!(
                                            "handler returned a malformed completion result: {e}"
                                        ))
                                    })?;
                                Ok(result)
                            }
                            _ => Err(Error::internal(
                                "a completion handler must return a completion result",
                            )),
                        }
                    }
                },
            );
        }
        if let Some(skills) = skill_set(&spec)? {
            router = router.skills(skills);
        }
        let dynamic = if spec.dynamic {
            let (with, dynamic) =
                Dynamic::attach(router, Arc::clone(&host), spec.dynamic_kinds.as_deref());
            router = with;
            Some(dynamic)
        } else {
            None
        };
        Ok(Self {
            router,
            spec,
            dynamic,
            notifier: Notifier::default(),
        })
    }

    /// The handle for adding and removing tools, prompts and resources while
    /// serving. `None` unless the spec set `dynamic`.
    pub fn dynamic(&self) -> Option<Dynamic> {
        self.dynamic.clone()
    }

    /// The handle for notifications that no request caused. Take it before
    /// serving; it starts to deliver once the HTTP transport is up.
    pub fn notifier(&self) -> Notifier {
        self.notifier.clone()
    }

    /// Serve over stdio until stdin closes.
    pub async fn serve_stdio(self) -> Result<(), BuildError> {
        let unknown_tool = compat::CompatLayer::from_spec(&self.spec);
        // Annotation members the engine cannot carry are put back in what is
        // written, which needs streams of our own (see `annotations_extra`).
        let extras = annotations_extra::wanted(&self.spec);
        // Whole progress numbers are put right in what is written, too.
        let numbers = self
            .spec
            .js_numbers
            .then_some(progress_numbers::rewrite as annotations_extra::Rewrite);
        if self.spec.stdio_client_requests == Some(true) {
            // The two-way transport lets a handler send sampling, elicitation
            // and roots requests to the client over the pipe.
            let mut transport = tower_mcp::BidirectionalStdioTransport::new(self.router);
            let ordered = self.spec.stdio_ordered_dispatch;
            if self.spec.stdio_handshake_barrier || ordered || extras || numbers.is_some() {
                let announce = self.spec.raw_methods.as_ref().is_some_and(|raw| {
                    raw.methods.iter().any(|m| m == "notifications/initialized")
                });
                let (reader, writer) = stdio_gate::streams(announce, ordered);
                let writer = annotations_extra::Writer::new(writer, extras);
                let writer = annotations_extra::Writer::with(writer, numbers);
                return match unknown_tool {
                    Some(layer) => {
                        transport
                            .layer(layer)
                            .run_with_streams(reader, writer)
                            .await
                    }
                    None => transport.run_with_streams(reader, writer).await,
                }
                .map_err(bad);
            }
            return match unknown_tool {
                Some(layer) => transport.layer(layer).run().await,
                None => transport.run().await,
            }
            .map_err(bad);
        }
        let mut transport = StdioTransport::new(self.router);
        if self.spec.stdio_ordered_dispatch {
            // This transport, too, runs each request on a task of its own:
            // the same pipe keeps the start of the handlers in order.
            let (reader, writer) = stdio_gate::streams(false, true);
            let writer = annotations_extra::Writer::new(writer, extras && unknown_tool.is_some());
            let writer = annotations_extra::Writer::with(writer, numbers);
            return match unknown_tool {
                Some(layer) => {
                    transport
                        .layer(layer)
                        .run_with_streams(reader, writer)
                        .await
                }
                None => transport.run_with_streams(reader, writer).await,
            }
            .map_err(bad);
        }
        if extras && let Some(layer) = unknown_tool.clone() {
            let (reader, writer) = stdio_gate::streams(false, false);
            let writer = annotations_extra::Writer::new(writer, true);
            let writer = annotations_extra::Writer::with(writer, numbers);
            return transport
                .layer(layer)
                .run_with_streams(reader, writer)
                .await
                .map_err(bad);
        }
        if numbers.is_some() {
            let (reader, writer) = stdio_gate::streams(false, false);
            let writer = annotations_extra::Writer::with(writer, numbers);
            return match unknown_tool {
                Some(layer) => {
                    transport
                        .layer(layer)
                        .run_with_streams(reader, writer)
                        .await
                }
                None => transport.run_with_streams(reader, writer).await,
            }
            .map_err(bad);
        }
        match unknown_tool {
            Some(layer) => transport.layer(layer).run().await,
            None => transport.run().await,
        }
        .map_err(bad)
    }

    /// Bind the HTTP listener. Split from [`serve_http`](Self::serve_http) so
    /// the caller can report the bound address (port 0) before serving.
    pub async fn bind(&self) -> Result<tokio::net::TcpListener, BuildError> {
        let http = &self.spec.http;
        tokio::net::TcpListener::bind((http.host.as_str(), http.port))
            .await
            .map_err(|e| bad(format!("cannot listen on {}:{}: {e}", http.host, http.port)))
    }

    /// Serve streamable HTTP on `listener` until `shutdown` resolves.
    pub async fn serve_http(
        self,
        listener: tokio::net::TcpListener,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> Result<(), BuildError> {
        let http = self.spec.http.clone();
        let post_notifications = http.post_notifications != Some(false);
        let mut transport =
            HttpTransport::new(self.router).external_notifications(self.notifier.connect());
        if post_notifications {
            transport = transport.bridge_extension::<post_stream::PostStream>();
        }
        if !http.protocol_versions.is_empty() {
            transport = transport
                .protocol_versions(http.protocol_versions.iter().cloned())
                .map_err(|e| bad(format!("protocolVersions: {e}")))?;
        }
        if http.sampling {
            transport = transport.with_sampling();
        }
        if let Some(sse) = http.sse_responses {
            transport = transport.sse_responses(sse);
        }
        if http.disable_origin_validation {
            transport = transport.disable_origin_validation();
        }
        if http.disable_host_validation {
            transport = transport.disable_host_validation();
        }
        if !http.allowed_origins.is_empty() {
            transport = transport.allowed_origins(http.allowed_origins.clone());
        }
        if !http.allowed_hosts.is_empty() {
            transport = transport.allowed_hosts(http.allowed_hosts.clone());
        }
        if let Some(bytes) = http.max_body_size {
            transport = transport.max_body_size(bytes);
        }
        if let Some(secs) = http.session_ttl_secs {
            transport = transport.session_ttl(Duration::from_secs(secs));
        }
        if let Some(max) = http.max_sessions {
            transport = transport.max_sessions(max);
        }
        // `HttpTransport::layer` keeps only the layer of its last call, so the
        // layers the spec asks for are installed together, in one call.
        let unknown_tool = compat::CompatLayer::from_spec(&self.spec);
        let mut app = auth::into_router(transport, &http, &listener, unknown_tool).await?;
        if annotations_extra::wanted(&self.spec) {
            // Next to the transport: it rewrites the engine's own answer.
            app = app.layer(axum::middleware::from_fn(annotations_extra::middleware));
        }
        if self.spec.js_numbers {
            // Next to the transport as well: it rewrites the engine's own streams.
            app = app.layer(progress_numbers::Layer);
        }
        if post_notifications {
            // Progress and log messages of a call go on its own POST response.
            app = app.layer(post_stream::PostStreamLayer);
        }
        if !http.response_headers.is_empty() {
            let mut headers = Vec::with_capacity(http.response_headers.len());
            for (name, value) in &http.response_headers {
                headers.push((
                    axum::http::HeaderName::try_from(name.as_str())
                        .map_err(|e| bad(format!("responseHeaders: {name}: {e}")))?,
                    axum::http::HeaderValue::try_from(value.as_str())
                        .map_err(|e| bad(format!("responseHeaders: {name}: {e}")))?,
                ));
            }
            let headers = Arc::new(headers);
            app = app.layer(axum::middleware::map_response(
                move |mut response: axum::response::Response| {
                    let headers = Arc::clone(&headers);
                    async move {
                        for (name, value) in headers.iter() {
                            response.headers_mut().insert(name.clone(), value.clone());
                        }
                        response
                    }
                },
            ));
        }
        // A call that reports progress writes several small events to one
        // response. Without this each waits for the client's delayed ACK of
        // the one before: about 40 ms per call on Linux.
        use axum::serve::ListenerExt;
        let listener = listener.tap_io(|tcp| {
            let _ = tcp.set_nodelay(true);
        });
        axum::serve(listener, app)
            .with_graceful_shutdown(shutdown)
            .await
            .map_err(bad)
    }
}
