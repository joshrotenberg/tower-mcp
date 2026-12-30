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
    experimental: Option<HashMap<String, Value>>,
}

/// See [`RawMethodsSpec`](crate::spec::RawMethodsSpec).
struct Raw {
    tool: String,
    methods: std::collections::HashSet<String>,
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
            && spec.experimental_capabilities.is_none()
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
                experimental: spec.experimental_capabilities.clone(),
                raw: spec.raw_methods.as_ref().map(|raw| Raw {
                    tool: raw.tool.clone(),
                    methods: raw.methods.iter().cloned().collect(),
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
        let raw = self.settings.raw.as_ref().and_then(|raw| {
            let (method, params) = raw_parts(&request.inner)?;
            raw.methods
                .contains(method)
                .then(|| (method, params, raw.tool.clone()))
        });
        if let Some((method, params, tool)) = raw {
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
            let future = self.inner.call(request);
            return Box::pin(async move {
                let mut response = future.await?;
                if let Ok(McpResponse::CallTool(result)) = &mut response.inner {
                    response.inner = match take_rpc_error(result) {
                        Some(error) => Err(error),
                        None if result.is_error => Err(internal(result.all_text())),
                        None => raw_response(
                            method,
                            result.structured_content.take().unwrap_or(Value::Null),
                        ),
                    };
                }
                Ok(response)
            });
        }
        if matches!(request.inner, McpRequest::CallTool(_)) {
            // A tool with `rpcErrors` answers a JSON-RPC error through a
            // marked result (see `RPC_ERROR_KEY`).
            let future = self.dispatch(request);
            return Box::pin(async move {
                let mut response = future.await?;
                if let Ok(McpResponse::CallTool(result)) = &response.inner
                    && let Some(error) = take_rpc_error(result)
                {
                    response.inner = Err(error);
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
                            data: None,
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
                if settings.order.is_some() =>
            {
                let settings = Arc::clone(settings);
                let future = self.inner.call(request);
                Box::pin(async move {
                    let mut response = future.await?;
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
                    Ok(response)
                })
            }
            McpRequest::ReadResource(_) | McpRequest::GetPrompt(_)
                if settings.read_error_code.is_some() =>
            {
                let code = settings.read_error_code;
                let future = self.inner.call(request);
                Box::pin(async move {
                    let mut response = future.await?;
                    if let (Some(code), Err(error)) = (code, &mut response.inner) {
                        error.code = code;
                        error.data = None;
                    }
                    Ok(response)
                })
            }
            McpRequest::Initialize(_) if settings.experimental.is_some() => {
                let settings = Arc::clone(settings);
                let future = self.inner.call(request);
                Box::pin(async move {
                    let mut response = future.await?;
                    if let Ok(McpResponse::Initialize(result)) = &mut response.inner {
                        result.capabilities.experimental = settings.experimental.clone();
                    }
                    Ok(response)
                })
            }
            _ => Box::pin(self.inner.call(request)),
        }
    }
}
