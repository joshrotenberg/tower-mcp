//! A request whose handler panics is answered on every async stdio transport.
//!
//! Each request runs in its own task, so a panic used to end the task without
//! a response and the client waited for one that could not arrive.

use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};
use tower::layer::util::Identity;
use tower_mcp::{
    BidirectionalStdioTransport, GenericStdioTransport, McpRouter, PanicPolicy, ReadResourceResult,
    ResourceBuilder, StdioTransport,
};

const FRAMES: &str = concat!(
    r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"panics","version":"0"}}}"#,
    "\n",
    r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    "\n",
    r#"{"jsonrpc":"2.0","id":2,"method":"resources/read","params":{"uri":"memory://boom"}}"#,
    "\n",
);
const PING: &str = "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"ping\"}\n";

#[derive(Clone, Copy, Debug)]
enum Kind {
    Plain,
    Layered,
    Generic,
    Bidirectional,
}

async fn read() -> tower_mcp::Result<ReadResourceResult> {
    panic!("private handler panic");
}

fn router(policy: Option<PanicPolicy>) -> McpRouter {
    let router = McpRouter::new().server_info("panics", "0").resource(
        ResourceBuilder::new("memory://boom")
            .name("boom")
            .handler(read)
            .build(),
    );
    match policy {
        Some(policy) => router.catch_panics_with(policy),
        None => router,
    }
}

async fn serve(kind: Kind, router: McpRouter, input: DuplexStream, output: DuplexStream) {
    match kind {
        Kind::Plain => {
            StdioTransport::new(router)
                .run_with_streams(input, output)
                .await
        }
        Kind::Layered => {
            StdioTransport::new(router)
                .layer(Identity::new())
                .run_with_streams(input, output)
                .await
        }
        Kind::Generic => {
            GenericStdioTransport::new(router)
                .run_with_streams(input, output)
                .await
        }
        Kind::Bidirectional => {
            BidirectionalStdioTransport::new(router)
                .run_with_streams(input, output)
                .await
        }
    }
    .expect("run");
}

/// Panic in request 2, then check that the connection still answers a ping.
async fn panic_message(kind: Kind, policy: Option<PanicPolicy>) -> serde_json::Value {
    let (mut stdin, server_stdin) = tokio::io::duplex(8192);
    let (server_stdout, stdout) = tokio::io::duplex(8192);
    tokio::spawn(serve(kind, router(policy), server_stdin, server_stdout));
    let mut lines = BufReader::new(stdout).lines();
    let mut next = async || -> serde_json::Value {
        let line = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
            .await
            .unwrap_or_else(|_| panic!("{kind:?}: no response"))
            .unwrap()
            .expect("the connection must stay open");
        serde_json::from_str(&line).unwrap()
    };

    stdin.write_all(FRAMES.as_bytes()).await.unwrap();
    assert_eq!(next().await["id"], 1, "{kind:?}");
    let reply = next().await;
    assert_eq!(reply["id"], 2, "{kind:?}: {reply}");
    assert_eq!(reply["error"]["code"], -32603, "{kind:?}: {reply}");

    stdin.write_all(PING.as_bytes()).await.unwrap();
    assert_eq!(next().await["id"], 3, "{kind:?}");
    reply["error"]["message"].clone()
}

#[tokio::test]
async fn a_panicking_request_gets_a_correlated_internal_error() {
    for kind in [
        Kind::Plain,
        Kind::Layered,
        Kind::Generic,
        Kind::Bidirectional,
    ] {
        assert_eq!(
            panic_message(kind, None).await,
            "Request dispatch task panicked",
            "{kind:?}"
        );
    }
}

/// `Kind::Generic` is absent: it is built from a service and has no router to
/// read a policy from.
#[tokio::test]
async fn a_redacted_policy_selects_the_error_text() {
    for kind in [Kind::Plain, Kind::Layered, Kind::Bidirectional] {
        let policy = PanicPolicy::redacted("redacted");
        assert_eq!(
            panic_message(kind, Some(policy)).await,
            "redacted",
            "{kind:?}"
        );
    }
}
