//! Optional behaviours for servers that keep another framework's conventions.
//!
//! The engine answers a call of a tool it does not know with JSON-RPC
//! `-32602`. Some frameworks (FastMCP, the official Python SDK) answer with a
//! tool result marked `isError` instead. [`UnknownToolLayer`] gives a ported
//! server that answer, without touching the engine.

use std::sync::Arc;
use std::task::{Context, Poll};

use tower_mcp::protocol::McpRequest;
use tower_mcp::{CallToolResult, McpResponse, RouterRequest, RouterResponse};

use crate::BoxFuture;

/// Turns the engine's "unknown tool" error into a tool result with `isError`.
#[derive(Clone)]
pub struct UnknownToolLayer {
    template: Arc<str>,
}

impl UnknownToolLayer {
    /// `template` is the text of the result; `{name}` is replaced by the
    /// name the client asked for.
    pub fn new(template: &str) -> Self {
        Self {
            template: template.into(),
        }
    }
}

impl<S> tower_layer::Layer<S> for UnknownToolLayer {
    type Service = UnknownTool<S>;

    fn layer(&self, inner: S) -> Self::Service {
        UnknownTool {
            inner,
            template: Arc::clone(&self.template),
        }
    }
}

/// The service made by [`UnknownToolLayer`].
#[derive(Clone)]
pub struct UnknownTool<S> {
    inner: S,
    template: Arc<str>,
}

impl<S> tower_service::Service<RouterRequest> for UnknownTool<S>
where
    S: tower_service::Service<RouterRequest, Response = RouterResponse>,
    S::Future: Send + 'static,
{
    type Response = RouterResponse;
    type Error = S::Error;
    type Future = BoxFuture<Result<RouterResponse, S::Error>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, request: RouterRequest) -> Self::Future {
        let name = match &request.inner {
            McpRequest::CallTool(params) => Some(params.name.clone()),
            _ => None,
        };
        let future = self.inner.call(request);
        let Some(name) = name else {
            return Box::pin(future);
        };
        let template = Arc::clone(&self.template);
        Box::pin(async move {
            let mut response = future.await?;
            let unknown = matches!(
                &response.inner,
                Err(e) if e.code == -32602 && e.message == format!("Unknown tool: {name}")
            );
            if unknown {
                response.inner = Ok(McpResponse::CallTool(CallToolResult::error(
                    template.replace("{name}", &name),
                )));
            }
            Ok(response)
        })
    }
}
