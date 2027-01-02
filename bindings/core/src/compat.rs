//! Optional behaviours for servers that keep another framework's conventions.
//!
//! A server ported from FastMCP or from the official Python SDK must look the
//! same to its clients as before. Three things those frameworks do differ
//! from the engine and cannot be done by a handler, so [`CompatLayer`] does
//! them around the router, without touching the engine:
//!
//! - a call of an unknown tool is answered with a tool result marked
//!   `isError` (the engine answers JSON-RPC `-32602`);
//! - lists come in registration order (the engine sorts by name);
//! - `arguments` that is not an object is a JSON-RPC error before any handler
//!   runs;
//! - errors of `resources/read` and `prompts/get` carry one fixed code, and
//!   `initialize` advertises `capabilities.experimental` (the official Python
//!   SDK's 1.x line).
//!
//! Each is off unless the spec asks for it.

use std::collections::HashMap;
use std::sync::Arc;
use std::task::{Context, Poll};

use serde_json::{Value, json};

use tower_mcp::protocol::McpRequest;
use tower_mcp::{CallToolResult, JsonRpcError, McpResponse, RouterRequest, RouterResponse};

use crate::BoxFuture;
use crate::spec::ServerSpec;

/// The name this layer had when the unknown-tool answer was all it did.
pub type UnknownToolLayer = CompatLayer;

#[derive(Default)]
struct Settings {
    unknown_tool: Option<String>,
    invalid_arguments: Option<String>,
    order: Option<Order>,
    raw: Option<Raw>,
    read_error_code: Option<i32>,
    unknown_resource_code: Option<i32>,
    unknown_prompt_code: Option<i32>,
    invalid_arguments_data: Option<Value>,
    explicit_is_error_false: bool,
    /// The wording of the refusals of `resources/read` and `prompts/get`;
    /// `None` when the spec changes none of it.
    refusals: Option<Refusals>,
    experimental: Option<HashMap<String, Value>>,
    unlisted_tools: Option<std::collections::HashSet<String>>,
    listed_templates: Option<HashMap<String, String>>,
    handshake_versions: Option<Vec<String>>,
    /// Set when annotation members the engine drops are carried through it
    /// (see `annotations_extra`): the ones each registered tool declared.
    annotation_extras: Option<HashMap<String, serde_json::Map<String, Value>>>,
    /// An `initialize` was answered and the language side has not been told
    /// yet that the handshake is over (see `call`).
    handshaken: std::sync::atomic::AtomicBool,
}

/// See the spec fields of the same names.
struct Refusals {
    unknown_resource_message: Option<String>,
    unknown_resource_data: Option<bool>,
    unknown_prompt_message: Option<String>,
    missing_prompt_arguments_message: Option<String>,
    missing_prompt_arguments_code: Option<i32>,
    missing_prompt_arguments_data: Option<bool>,
}

impl Refusals {
    fn from_spec(spec: &ServerSpec) -> Option<Self> {
        let refusals = Self {
            unknown_resource_message: spec.unknown_resource_message.clone(),
            unknown_resource_data: spec.unknown_resource_data,
            unknown_prompt_message: spec.unknown_prompt_message.clone(),
            missing_prompt_arguments_message: spec.missing_prompt_arguments_message.clone(),
            missing_prompt_arguments_code: spec.missing_prompt_arguments_code,
            missing_prompt_arguments_data: spec.missing_prompt_arguments_data,
        };
        let any = refusals.unknown_resource_message.is_some()
            || refusals.unknown_resource_data.is_some()
            || refusals.unknown_prompt_message.is_some()
            || refusals.missing_prompt_arguments_message.is_some()
            || refusals.missing_prompt_arguments_code.is_some()
            || refusals.missing_prompt_arguments_data.is_some();
        any.then_some(refusals)
    }
}

/// A string as Python's `repr` writes it.
fn python_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(text.len() + 2);
    out.push(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// The message of the spec for a `prompts/get` the engine refused for the
/// arguments `missing` (the engine's `data.missingArguments`).
fn missing_arguments_message(template: &str, name: &str, missing: &[Value]) -> String {
    let names: Vec<&str> = missing.iter().filter_map(Value::as_str).collect();
    let quoted: Vec<String> = names.iter().map(|name| python_repr(name)).collect();
    let template = template
        .replace("{names:repr}", &quoted.join(", "))
        .replace("{names}", &names.join(", "));
    named(&template, "name", name)
}

/// `template` with `{key}` replaced by `value` and `{key:repr}` by `value`
/// as Python's `repr` writes it.
fn named(template: &str, key: &str, value: &str) -> String {
    let quoted = format!("{{{key}:repr}}");
    let template = if template.contains(&quoted) {
        template.replace(&quoted, &python_repr(value))
    } else {
        template.to_owned()
    };
    template.replace(&format!("{{{key}}}"), value)
}

/// A successful `tools/call` result with the `isError` member the engine
/// leaves out when it is false.
fn explicit_is_error(result: &CallToolResult) -> Option<McpResponse> {
    let Ok(Value::Object(mut members)) = serde_json::to_value(result) else {
        return None;
    };
    // Where the engine writes the member when it is true: after `content`.
    let at = members
        .keys()
        .position(|key| key == "content")
        .map_or(0, |at| at + 1);
    members.shift_insert(at, "isError".to_owned(), Value::Bool(false));
    Some(McpResponse::Raw(Value::Object(members)))
}

/// See [`RawMethodsSpec`](crate::spec::RawMethodsSpec).
struct Raw {
    tool: String,
    methods: std::collections::HashSet<String>,
    verbatim: bool,
}

/// The result of a request from what the handler of a `verbatim` spec
/// returned: the `result` member, untouched.
fn verbatim_response(mut returned: Value) -> McpResponse {
    McpResponse::Raw(
        returned
            .get_mut("result")
            .map(Value::take)
            .unwrap_or(Value::Null),
    )
}

/// Key in the `_meta` of a tool result that stands for a JSON-RPC error.
/// `build_tool` writes it for a tool with `rpcErrors`; the layer, which is
/// always installed, turns the result into the error. The engine itself
/// would make an `isError` result of any error a tool handler returns.
pub(crate) const RPC_ERROR_KEY: &str = "io.tower-mcp/rpcError";

/// The tool result that stands for the JSON-RPC error `code`, `message`, `data`.
pub(crate) fn rpc_error_result(code: i32, message: &str, data: Option<&Value>) -> CallToolResult {
    let mut result = CallToolResult::error(message);
    result.meta =
        Some(json!({ RPC_ERROR_KEY: { "code": code, "message": message, "data": data } }));
    result
}

fn take_rpc_error(result: &CallToolResult) -> Option<JsonRpcError> {
    let marker = result.meta.as_ref()?.get(RPC_ERROR_KEY)?;
    Some(JsonRpcError {
        code: marker["code"].as_i64().unwrap_or(-32603) as i32,
        message: marker["message"].as_str().unwrap_or_default().to_owned(),
        data: marker.get("data").filter(|d| !d.is_null()).cloned(),
    })
}

fn internal(message: String) -> JsonRpcError {
    JsonRpcError {
        code: -32603,
        message,
        data: None,
    }
}

/// The method name and params of a request the language side may answer whole.
fn raw_parts(request: &McpRequest) -> Option<(&'static str, Value)> {
    let (method, params) = match request {
        McpRequest::ListTools(p) => ("tools/list", serde_json::to_value(p)),
        McpRequest::CallTool(p) => ("tools/call", serde_json::to_value(p)),
        McpRequest::ListResources(p) => ("resources/list", serde_json::to_value(p)),
        McpRequest::ListResourceTemplates(p) => {
            ("resources/templates/list", serde_json::to_value(p))
        }
        McpRequest::ReadResource(p) => ("resources/read", serde_json::to_value(p)),
        McpRequest::ListPrompts(p) => ("prompts/list", serde_json::to_value(p)),
        McpRequest::GetPrompt(p) => ("prompts/get", serde_json::to_value(p)),
        McpRequest::Complete(p) => ("completion/complete", serde_json::to_value(p)),
        // These two params types are not `Serialize`.
        McpRequest::SubscribeResource(p) => ("resources/subscribe", Ok(json!({ "uri": p.uri }))),
        McpRequest::UnsubscribeResource(p) => {
            ("resources/unsubscribe", Ok(json!({ "uri": p.uri })))
        }
        _ => return None,
    };
    Some((method, params.unwrap_or(Value::Null)))
}

/// The typed response for `method` from the result object the handler made.
fn raw_response(method: &str, result: Value) -> Result<McpResponse, JsonRpcError> {
    fn typed<T: serde::de::DeserializeOwned>(
        method: &str,
        value: Value,
    ) -> Result<T, JsonRpcError> {
        serde_json::from_value(value).map_err(|e| {
            internal(format!(
                "the {method} handler returned a malformed result: {e}"
            ))
        })
    }
    Ok(match method {
        "tools/list" => McpResponse::ListTools(typed(method, result)?),
        "tools/call" => McpResponse::CallTool(typed(method, result)?),
        "resources/list" => McpResponse::ListResources(typed(method, result)?),
        "resources/templates/list" => McpResponse::ListResourceTemplates(typed(method, result)?),
        "resources/read" => McpResponse::ReadResource(typed(method, result)?),
        "prompts/list" => McpResponse::ListPrompts(typed(method, result)?),
        "completion/complete" => McpResponse::Complete(typed(method, result)?),
        "resources/subscribe" => McpResponse::SubscribeResource(typed(method, result)?),
        "resources/unsubscribe" => McpResponse::UnsubscribeResource(typed(method, result)?),
        _ => McpResponse::GetPrompt(typed(method, result)?),
    })
}

/// Position of every registered item in its list.
#[derive(Default)]
struct Order {
    tools: HashMap<String, usize>,
    resources: HashMap<String, usize>,
    templates: HashMap<String, usize>,
    prompts: HashMap<String, usize>,
}

fn positions<'a>(names: impl Iterator<Item = &'a String>) -> HashMap<String, usize> {
    names.enumerate().map(|(i, n)| (n.clone(), i)).collect()
}

/// Items registered after the spec was built keep the engine's order, after
/// the ones the spec names.
fn sort<T>(items: &mut [T], order: &HashMap<String, usize>, key: impl Fn(&T) -> &str) {
    items.sort_by_key(|item| order.get(key(item)).copied().unwrap_or(usize::MAX));
}

/// Applies the conventions a [`ServerSpec`] asks for.
#[derive(Clone)]
pub struct CompatLayer {
    settings: Arc<Settings>,
}

impl CompatLayer {
    /// Only the unknown-tool answer: `template` is the text of the result;
    /// `{name}` is replaced by the name the client asked for.
    pub fn new(template: &str) -> Self {
        Self {
            settings: Arc::new(Settings {
                unknown_tool: Some(template.to_owned()),
                ..Settings::default()
            }),
        }
    }

    /// The layer for `spec`, or `None` when it asks for none of this.
    pub fn from_spec(spec: &ServerSpec) -> Option<Self> {
        let rpc_errors = spec.raw_methods.is_some()
            || spec.tool_rpc_errors
            || spec.tools.iter().any(|tool| tool.rpc_errors);
        if spec.unknown_tool_result.is_none()
            && spec.invalid_arguments_error.is_none()
            && !spec.registration_order
            && spec.read_error_code.is_none()
            && spec.unknown_resource_code.is_none()
            && spec.unknown_prompt_code.is_none()
            && !spec.explicit_is_error_false
            && Refusals::from_spec(spec).is_none()
            && spec.experimental_capabilities.is_none()
            && spec.unlisted_tools.is_none()
            && spec.listed_templates.is_none()
            && spec.handshake_versions.is_none()
            && !crate::annotations_extra::wanted(spec)
            && !rpc_errors
        {
            return None;
        }
        let order = spec.registration_order.then(|| {
            let mut order = Order {
                tools: positions(spec.tools.iter().map(|t| &t.name)),
                resources: positions(spec.resources.iter().map(|r| &r.uri)),
                templates: positions(spec.templates.iter().map(|t| &t.uri_template)),
                prompts: positions(spec.prompts.iter().map(|p| &p.name)),
            };
            // An explicit order wins over the one the spec's lists imply.
            if let Some(explicit) = &spec.list_order {
                for (given, slot) in [
                    (&explicit.tools, &mut order.tools),
                    (&explicit.resources, &mut order.resources),
                    (&explicit.templates, &mut order.templates),
                    (&explicit.prompts, &mut order.prompts),
                ] {
                    if let Some(keys) = given {
                        *slot = positions(keys.iter());
                    }
                }
            }
            order
        });
        Some(Self {
            settings: Arc::new(Settings {
                unknown_tool: spec.unknown_tool_result.clone(),
                invalid_arguments: spec.invalid_arguments_error.clone(),
                order,
                read_error_code: spec.read_error_code,
                unknown_resource_code: spec.unknown_resource_code,
                unknown_prompt_code: spec.unknown_prompt_code,
                invalid_arguments_data: spec.invalid_arguments_data.clone(),
                explicit_is_error_false: spec.explicit_is_error_false,
                refusals: Refusals::from_spec(spec),
                experimental: spec.experimental_capabilities.clone(),
                unlisted_tools: spec
                    .unlisted_tools
                    .as_ref()
                    .map(|names| names.iter().cloned().collect()),
                listed_templates: spec.listed_templates.clone(),
                handshake_versions: spec.handshake_versions.clone().filter(|v| !v.is_empty()),
                handshaken: Default::default(),
                annotation_extras: crate::annotations_extra::wanted(spec).then(|| {
                    let named = spec.tools.iter().filter_map(|tool| {
                        let members = tool.annotations_extra.as_ref()?;
                        (!members.is_empty()).then(|| (tool.name.clone(), members.clone()))
                    });
                    named.collect()
                }),
                raw: spec.raw_methods.as_ref().map(|raw| Raw {
                    tool: raw.tool.clone(),
                    methods: raw.methods.iter().cloned().collect(),
                    verbatim: raw.verbatim,
                }),
            }),
        })
    }
}

impl<S> tower_layer::Layer<S> for CompatLayer {
    type Service = Compat<S>;

    fn layer(&self, inner: S) -> Self::Service {
        Compat {
            inner,
            settings: Arc::clone(&self.settings),
        }
    }
}

/// The service made by [`CompatLayer`].
#[derive(Clone)]
pub struct Compat<S> {
    inner: S,
    settings: Arc<Settings>,
}

/// The name this service had when the unknown-tool answer was all it did.
pub type UnknownTool<S> = Compat<S>;

impl<S> tower_service::Service<RouterRequest> for Compat<S>
where
    S: tower_service::Service<RouterRequest, Response = RouterResponse>,
    S::Future: Send + 'static,
    S::Error: Send + 'static,
{
    type Response = RouterResponse;
    type Error = S::Error;
    type Future = BoxFuture<Result<RouterResponse, S::Error>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, mut request: RouterRequest) -> Self::Future {
        if let Some(raw) = &self.settings.raw
            && raw.methods.contains("notifications/initialized")
        {
            use std::sync::atomic::Ordering;
            // Client notifications do not pass through this service. The
            // first request behind the handshake stands in for
            // `notifications/initialized`: the language side hears of it
            // before that request is served, whoever answers the request.
            if matches!(request.inner, McpRequest::Initialize(_)) {
                self.settings.handshaken.store(true, Ordering::Release);
            } else if self.settings.handshaken.swap(false, Ordering::AcqRel) {
                let call = json!({ "name": raw.tool, "arguments": { "method": "notifications/initialized", "params": {} } });
                if let Ok(params) = serde_json::from_value(call) {
                    let mut hook = request.clone();
                    hook.id =
                        tower_mcp::protocol::RequestId::String("tower-mcp.initialized".to_owned());
                    hook.inner = McpRequest::CallTool(params);
                    let hook = self.inner.call(hook);
                    let rest = self.call(request);
                    return Box::pin(async move {
                        // What the hook answers is of no interest to the client.
                        let _ = hook.await;
                        rest.await
                    });
                }
            }
        }
        if let (Some(raw), McpRequest::Initialize(params)) = (&self.settings.raw, &request.inner)
            && raw.methods.contains("initialize")
        {
            // The engine answers the handshake first, so the session is set
            // up as always; then the language side's own `initialize` handler
            // runs, and what it returns is the answer the client gets.
            let params = serde_json::to_value(params).unwrap_or(Value::Null);
            let call = json!({ "name": raw.tool, "arguments": { "method": "initialize", "params": params } });
            let mut handler = request.clone();
            let verbatim = raw.verbatim;
            let engine = self.dispatch(request);
            let handler = match serde_json::from_value(call) {
                Ok(params) => {
                    handler.inner = McpRequest::CallTool(params);
                    self.inner.call(handler)
                }
                Err(_) => return engine,
            };
            return Box::pin(async move {
                let mut response = engine.await?;
                if response.inner.is_err() {
                    return Ok(response);
                }
                match handler.await?.inner {
                    Ok(McpResponse::CallTool(mut result)) => {
                        response.inner = match take_rpc_error(&result) {
                            Some(error) => Err(error),
                            None if result.is_error => Err(internal(result.all_text())),
                            None if verbatim => Ok(verbatim_response(
                                result.structured_content.take().unwrap_or(Value::Null),
                            )),
                            None => serde_json::from_value(
                                result.structured_content.take().unwrap_or(Value::Null),
                            )
                            .map(McpResponse::Initialize)
                            .map_err(|e| {
                                internal(format!(
                                    "the initialize handler returned a malformed result: {e}"
                                ))
                            }),
                        };
                    }
                    Ok(_) => {}
                    Err(error) => response.inner = Err(error),
                }
                Ok(response)
            });
        }
        let raw = self.settings.raw.as_ref().and_then(|raw| {
            let (method, params) = raw_parts(&request.inner)?;
            raw.methods
                .contains(method)
                .then(|| (method, params, raw.tool.clone(), raw.verbatim))
        });
        if let Some((method, params, tool, verbatim)) = raw {
            // The request becomes a call of the one tool that answers whole
            // requests; its `_meta` goes along so progress keeps working.
            let meta = params.get("_meta").cloned().unwrap_or(Value::Null);
            let mut call =
                json!({ "name": tool, "arguments": { "method": method, "params": params } });
            if !meta.is_null() {
                call["_meta"] = meta;
            }
            let id = request.id.clone();
            match serde_json::from_value(call) {
                Ok(params) => request.inner = McpRequest::CallTool(params),
                Err(e) => {
                    let inner = Err(internal(format!("cannot forward {method}: {e}")));
                    return Box::pin(async move { Ok(RouterResponse { id, inner }) });
                }
            }
            let extras = method == "tools/list" && self.settings.annotation_extras.is_some();
            let explicit = self.settings.explicit_is_error_false;
            let future = self.inner.call(request);
            return Box::pin(async move {
                let mut response = future.await?;
                if let Ok(McpResponse::CallTool(result)) = &mut response.inner {
                    response.inner = match take_rpc_error(result) {
                        Some(error) => Err(error),
                        None if result.is_error => Err(internal(result.all_text())),
                        None if verbatim => Ok(verbatim_response(
                            result.structured_content.take().unwrap_or(Value::Null),
                        )),
                        None => {
                            let mut listed =
                                result.structured_content.take().unwrap_or(Value::Null);
                            if extras {
                                crate::annotations_extra::stash(&mut listed);
                            }
                            // A `tools/call` the language side answered whole
                            // is a tool result like any other.
                            match raw_response(method, listed) {
                                Ok(McpResponse::CallTool(result))
                                    if explicit && !result.is_error =>
                                {
                                    Ok(explicit_is_error(&result)
                                        .unwrap_or(McpResponse::CallTool(result)))
                                }
                                other => other,
                            }
                        }
                    };
                }
                Ok(response)
            });
        }
        if matches!(request.inner, McpRequest::CallTool(_)) {
            // A tool with `rpcErrors` answers a JSON-RPC error through a
            // marked result (see `RPC_ERROR_KEY`).
            let explicit = self.settings.explicit_is_error_false;
            let future = self.dispatch(request);
            return Box::pin(async move {
                let mut response = future.await?;
                if let Ok(McpResponse::CallTool(result)) = &response.inner {
                    if let Some(error) = take_rpc_error(result) {
                        response.inner = Err(error);
                    } else if explicit
                        && !result.is_error
                        && let Some(raw) = explicit_is_error(result)
                    {
                        response.inner = Ok(raw);
                    }
                }
                Ok(response)
            });
        }
        self.dispatch(request)
    }
}

impl<S> Compat<S>
where
    S: tower_service::Service<RouterRequest, Response = RouterResponse>,
    S::Future: Send + 'static,
    S::Error: Send + 'static,
{
    /// `resources/read` and `prompts/get` for a spec with [`Refusals`]: the
    /// engine's refusals in the spec's words, codes and with or without data.
    fn refuse(&mut self, request: RouterRequest) -> BoxFuture<Result<RouterResponse, S::Error>> {
        let settings = Arc::clone(&self.settings);
        let (uri, name) = match &request.inner {
            McpRequest::ReadResource(params) => (Some(params.uri.clone()), None),
            McpRequest::GetPrompt(params) => (None, Some(params.name.clone())),
            _ => (None, None),
        };
        let future = self.inner.call(request);
        Box::pin(async move {
            let mut response = future.await?;
            let (Err(error), Some(refusals)) = (&mut response.inner, &settings.refusals) else {
                return Ok(response);
            };
            // Each refusal is known by the engine's own words for it.
            let unknown_resource = uri
                .as_ref()
                .is_some_and(|uri| error.message == format!("Resource not found: {uri}"));
            let unknown_prompt = name
                .as_ref()
                .is_some_and(|name| error.message == format!("Prompt not found: {name}"));
            let missing = match (&name, &error.data) {
                (Some(_), Some(data)) if error.code == -32602 => data
                    .get("missingArguments")
                    .and_then(Value::as_array)
                    .cloned(),
                _ => None,
            };
            let code = if unknown_resource {
                settings.unknown_resource_code
            } else if unknown_prompt {
                settings.unknown_prompt_code
            } else if missing.is_some() {
                refusals.missing_prompt_arguments_code
            } else {
                None
            }
            .or(settings.read_error_code);
            if let Some(code) = code {
                error.code = code;
            }
            // As before these options: a changed code comes without data.
            let mut keep = code.is_none();
            if unknown_resource {
                if let (Some(template), Some(uri)) = (&refusals.unknown_resource_message, &uri) {
                    error.message = named(template, "uri", uri);
                }
                keep = refusals.unknown_resource_data.unwrap_or(keep);
            } else if unknown_prompt {
                if let (Some(template), Some(name)) = (&refusals.unknown_prompt_message, &name) {
                    error.message = named(template, "name", name);
                }
            } else if let (Some(missing), Some(name)) = (&missing, &name) {
                if let Some(template) = &refusals.missing_prompt_arguments_message {
                    error.message = missing_arguments_message(template, name, missing);
                }
                keep = refusals.missing_prompt_arguments_data.unwrap_or(keep);
            }
            if !keep {
                error.data = None;
            }
            Ok(response)
        })
    }

    fn dispatch(&mut self, request: RouterRequest) -> BoxFuture<Result<RouterResponse, S::Error>> {
        let settings = &self.settings;
        match &request.inner {
            McpRequest::CallTool(params) => {
                if let Some(message) = &settings.invalid_arguments
                    && !(params.arguments.is_object() || params.arguments.is_null())
                {
                    let response = RouterResponse {
                        id: request.id.clone(),
                        inner: Err(JsonRpcError {
                            code: -32602,
                            message: message.clone(),
                            data: settings.invalid_arguments_data.clone(),
                        }),
                    };
                    return Box::pin(async move { Ok(response) });
                }
                if settings.unknown_tool.is_none() {
                    return Box::pin(self.inner.call(request));
                }
                let name = params.name.clone();
                let settings = Arc::clone(settings);
                let future = self.inner.call(request);
                Box::pin(async move {
                    let mut response = future.await?;
                    let unknown = matches!(
                        &response.inner,
                        Err(e) if e.code == -32602 && e.message == format!("Unknown tool: {name}")
                    );
                    if unknown && let Some(template) = &settings.unknown_tool {
                        response.inner = Ok(McpResponse::CallTool(CallToolResult::error(
                            template.replace("{name}", &name),
                        )));
                    }
                    Ok(response)
                })
            }
            McpRequest::ListTools(_)
            | McpRequest::ListResources(_)
            | McpRequest::ListResourceTemplates(_)
            | McpRequest::ListPrompts(_)
                if settings.order.is_some()
                    || settings.unlisted_tools.is_some()
                    || settings.listed_templates.is_some()
                    || settings
                        .annotation_extras
                        .as_ref()
                        .is_some_and(|extras| !extras.is_empty()) =>
            {
                let settings = Arc::clone(settings);
                let future = self.inner.call(request);
                Box::pin(async move {
                    let mut response = future.await?;
                    if let (Some(unlisted), Ok(McpResponse::ListTools(r))) =
                        (&settings.unlisted_tools, &mut response.inner)
                    {
                        r.tools.retain(|tool| !unlisted.contains(&tool.name));
                    }
                    if let (Some(extras), Ok(McpResponse::ListTools(r))) =
                        (&settings.annotation_extras, &mut response.inner)
                    {
                        for tool in &mut r.tools {
                            if let Some(members) = extras.get(&tool.name) {
                                crate::annotations_extra::mark(tool, members);
                            }
                        }
                    }
                    if let (Some(order), Ok(result)) = (&settings.order, &mut response.inner) {
                        match result {
                            McpResponse::ListTools(r) => {
                                sort(&mut r.tools, &order.tools, |t| &t.name)
                            }
                            McpResponse::ListResources(r) => {
                                sort(&mut r.resources, &order.resources, |x| &x.uri)
                            }
                            McpResponse::ListResourceTemplates(r) => {
                                sort(&mut r.resource_templates, &order.templates, |x| {
                                    &x.uri_template
                                })
                            }
                            McpResponse::ListPrompts(r) => {
                                sort(&mut r.prompts, &order.prompts, |p| &p.name)
                            }
                            _ => {}
                        }
                    }
                    // After the sort, which goes by the registered templates.
                    if let (Some(listed), Ok(McpResponse::ListResourceTemplates(r))) =
                        (&settings.listed_templates, &mut response.inner)
                    {
                        for template in &mut r.resource_templates {
                            if let Some(shown) = listed.get(&template.uri_template) {
                                template.uri_template = shown.clone();
                            }
                        }
                    }
                    Ok(response)
                })
            }
            McpRequest::ReadResource(_) | McpRequest::GetPrompt(_)
                if settings.read_error_code.is_some()
                    || settings.unknown_resource_code.is_some()
                    || settings.unknown_prompt_code.is_some()
                    || settings.refusals.is_some() =>
            {
                if settings.refusals.is_some() {
                    return self.refuse(request);
                }
                let code = settings.read_error_code;
                // The engine's own answer for a URI or a prompt name nothing serves, and its code here.
                let unknown = match &request.inner {
                    McpRequest::ReadResource(params) => settings
                        .unknown_resource_code
                        .map(|code| (format!("Resource not found: {}", params.uri), code)),
                    McpRequest::GetPrompt(params) => settings
                        .unknown_prompt_code
                        .map(|code| (format!("Prompt not found: {}", params.name), code)),
                    _ => None,
                };
                let future = self.inner.call(request);
                Box::pin(async move {
                    let mut response = future.await?;
                    if let Err(error) = &mut response.inner {
                        let code = match &unknown {
                            Some((message, code)) if error.message == *message => Some(*code),
                            _ => code,
                        };
                        if let Some(code) = code {
                            error.code = code;
                            error.data = None;
                        }
                    }
                    Ok(response)
                })
            }
            McpRequest::Initialize(params)
                if settings.experimental.is_some() || settings.handshake_versions.is_some() =>
            {
                let settings = Arc::clone(settings);
                let requested = params.protocol_version.clone();
                let future = self.inner.call(request);
                Box::pin(async move {
                    let mut response = future.await?;
                    if let Ok(McpResponse::Initialize(result)) = &mut response.inner {
                        if settings.experimental.is_some() {
                            result.capabilities.experimental = settings.experimental.clone();
                        }
                        if let Some(versions) = &settings.handshake_versions {
                            result.protocol_version = if versions.contains(&requested) {
                                requested
                            } else {
                                versions[0].clone()
                            };
                        }
                    }
                    Ok(response)
                })
            }
            _ => Box::pin(self.inner.call(request)),
        }
    }
}
