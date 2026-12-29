//! The benchmark's reference point: the same one-tool echo server as the
//! Python and Node examples, on the Rust engine directly. What the bindings
//! lose against this is the cost of the language boundary.
//!
//! `tm-native-echo http <port>` or `tm-native-echo stdio`.
//!
//! `tm-native-echo null <port>` is not an MCP server: it answers every POST
//! with a canned reply and does no protocol work. It shows how many requests
//! per second the load client and the machine's loopback can carry, which is
//! the ceiling for every other row.

use serde::Deserialize;
use tower_mcp::schemars::JsonSchema;
use tower_mcp::{CallToolResult, HttpTransport, McpRouter, StdioTransport, ToolBuilder};

#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(crate = "tower_mcp::schemars")]
struct EchoInput {
    text: String,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let transport = args.next().unwrap_or_else(|| "http".into());
    let port: u16 = args.next().map(|p| p.parse()).transpose()?.unwrap_or(8000);

    let echo = ToolBuilder::new("echo")
        .description("Echo the text back.")
        .handler(|input: EchoInput| async move { Ok(CallToolResult::text(input.text)) })
        .build();
    let router = McpRouter::new().server_info("echo", "0.0.0").tool(echo);

    match transport.as_str() {
        "stdio" => StdioTransport::new(router).run().await?,
        "null" => {
            let app = axum::Router::new().route("/mcp", axum::routing::post(canned));
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
            axum::serve(listener, app).await?
        }
        _ => {
            // Same path as the bindings' default, so one client URL fits all.
            let app = HttpTransport::new(router).into_router_at("/mcp");
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
            axum::serve(listener, app).await?
        }
    }
    Ok(())
}

/// The least a reply can be and still pass the load client's checks.
async fn canned(body: axum::body::Bytes) -> axum::response::Response {
    use axum::response::IntoResponse;
    let request: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    let Some(id) = request.get("id") else {
        return axum::http::StatusCode::ACCEPTED.into_response();
    };
    let result = if request["method"] == "initialize" {
        r#"{"protocolVersion":"2025-11-25","capabilities":{},"serverInfo":{"name":"null","version":"0"}}"#
    } else {
        r#"{"content":[{"type":"text","text":"hello"}]}"#
    };
    (
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{result}}}"#),
    )
        .into_response()
}
