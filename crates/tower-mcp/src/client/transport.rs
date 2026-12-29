//! Client transport trait for raw JSON message I/O.
//!
//! This module defines the [`ClientTransport`] trait, the low-level abstraction
//! for sending and receiving JSON-RPC messages over a transport mechanism.
//!
//! Unlike the previous `ClientTransport` which bundled request/response
//! correlation, this trait provides raw message I/O. The [`McpClient`](super::McpClient)
//! handles correlation, multiplexing, and dispatch in its background task.

use async_trait::async_trait;

use crate::error::{Delivery, JsonRpcError, Result};
use crate::protocol::RequestId;

/// One item a transport hands the client: a message from the server, or a
/// request the transport itself failed (#1730).
///
/// Returned by [`ClientTransport::recv_event`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum TransportEvent {
    /// A raw JSON-RPC message from the server.
    Message(String),
    /// A request that failed in the transport, with how far it got.
    RequestFailed(RequestFailure),
}

/// A request a transport failed itself, rather than one the server answered.
///
/// The client delivers [`error`](Self::error) to the waiting caller as
/// [`Error::JsonRpc`](crate::Error::JsonRpc), with [`delivery`](Self::delivery)
/// readable through [`Error::delivery`](crate::Error::delivery). Unlike a
/// field in an error message, a server cannot forge this.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct RequestFailure {
    /// The JSON-RPC id of the failed request, as it was sent.
    pub id: serde_json::Value,
    /// The error the caller receives.
    pub error: JsonRpcError,
    /// Whether the request reached the server.
    pub delivery: Delivery,
    /// The HTTP status of the failure, when there was one.
    pub http_status: Option<u16>,
}

impl RequestFailure {
    /// Describe a request the transport failed.
    pub fn new(id: serde_json::Value, error: JsonRpcError, delivery: Delivery) -> Self {
        Self {
            id,
            error,
            delivery,
            http_status: None,
        }
    }

    /// Record the HTTP status of the failure.
    pub fn with_http_status(mut self, status: u16) -> Self {
        self.http_status = Some(status);
        self
    }

    /// The JSON-RPC error response this failure stands for, as transports
    /// reported it before [`ClientTransport::recv_event`] existed. Used by
    /// [`recv`](ClientTransport::recv) on a transport that overrides
    /// `recv_event`, so a direct `recv` caller sees no change.
    pub fn to_frame(&self) -> String {
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": self.id,
            "error": self.error,
        })
        .to_string()
    }
}

/// Low-level transport for sending and receiving raw JSON-RPC messages.
///
/// Implementations handle the physical I/O (stdio, HTTP, WebSocket) while
/// the [`McpClient`](super::McpClient) handles JSON-RPC framing, request/response
/// correlation, and server-initiated request dispatch.
///
/// # Implementing a Custom Transport
///
/// ```rust,ignore
/// use async_trait::async_trait;
/// use tower_mcp::client::ClientTransport;
/// use tower_mcp::error::Result;
///
/// struct MyTransport { /* ... */ }
///
/// #[async_trait]
/// impl ClientTransport for MyTransport {
///     async fn send(&mut self, message: &str) -> Result<()> {
///         // Write message to the transport
///         Ok(())
///     }
///
///     async fn recv(&mut self) -> Result<Option<String>> {
///         // Read next message, None on EOF
///         Ok(None)
///     }
///
///     fn is_connected(&self) -> bool { true }
///
///     async fn close(&mut self) -> Result<()> { Ok(()) }
/// }
/// ```
#[async_trait]
pub trait ClientTransport: Send + 'static {
    /// Send a raw JSON message to the server.
    ///
    /// The message is a complete JSON-RPC request, response, or notification
    /// serialized as a string. The transport adds any necessary framing
    /// (e.g., newline for stdio).
    async fn send(&mut self, message: &str) -> Result<()>;

    /// Receive the next raw JSON message from the server.
    ///
    /// Returns `Ok(Some(json))` for a message, `Ok(None)` for clean EOF/close,
    /// or `Err(...)` for transport errors.
    ///
    /// A transport with session recovery can return [`crate::Error::SessionExpired`]
    /// to request a new legacy handshake when its listener loses the session.
    /// Other non-message returns end the connection: the client's message loop
    /// stops reading and fails every pending request. Reserve them for the
    /// connection actually being over. A single message that arrives damaged,
    /// such as one the transport cannot decode, is not that; log it, drop it,
    /// and return the next one. [`StdioClientTransport`](super::StdioClientTransport)
    /// documents the reasoning in full.
    async fn recv(&mut self) -> Result<Option<String>>;

    /// Receive the next message, or a request this transport failed itself
    /// (#1730).
    ///
    /// The client reads this rather than [`recv`](Self::recv). The default
    /// wraps `recv`, so a transport that only returns messages needs nothing
    /// more. A transport that fails requests on its own (HTTP, where each
    /// request is its own exchange) overrides it to return
    /// [`TransportEvent::RequestFailed`] instead of a made-up JSON-RPC error
    /// message, which the client could not tell from a server's.
    ///
    /// A transport that wraps another must forward this method, or the inner
    /// transport's failures reach the client as server errors.
    async fn recv_event(&mut self) -> Result<Option<TransportEvent>> {
        Ok(self.recv().await?.map(TransportEvent::Message))
    }

    /// Whether the transport holds events it received before a session
    /// failure it has yet to report (#1774).
    ///
    /// While this is `true` the client only calls
    /// [`recv_event`](Self::recv_event), which must then return those events
    /// in order, followed by the failure, without waiting on the peer. It
    /// sends nothing and does not call [`reset_session`](Self::reset_session)
    /// until this is `false` again, so a request answered before the session
    /// ended gets its answer.
    ///
    /// The default is `false`, which suits a transport with no session to
    /// lose. A transport that wraps another must forward this method, or the
    /// client can reset the inner transport while it still holds events.
    fn has_pending_session_failure(&self) -> bool {
        false
    }

    /// Check if the transport is still connected.
    fn is_connected(&self) -> bool;

    /// Close the transport gracefully.
    ///
    /// After calling this, `recv()` should return `Ok(None)`.
    async fn close(&mut self) -> Result<()>;

    /// Reset the transport's session state for re-initialization.
    ///
    /// Called when the server indicates the session has expired. The
    /// transport should clear its session ID, stop any SSE streams,
    /// and prepare for a new `initialize` handshake.
    ///
    /// The default implementation is a no-op (for transports like stdio
    /// that don't have sessions).
    async fn reset_session(&mut self) {}

    /// Terminate the session an `initialize` left behind, without closing
    /// the transport.
    ///
    /// Called when `initialize` fails after the server may already have
    /// issued a session, so the server can release it now instead of waiting
    /// for it to idle out. The transport should end the session on the
    /// server, best effort, and then forget it as [`reset_session`] does.
    ///
    /// The default implementation is a no-op (for transports like stdio
    /// that don't have sessions).
    ///
    /// [`reset_session`]: ClientTransport::reset_session
    async fn end_session(&mut self) {}

    /// Cancel one in-flight request.
    ///
    /// Message-oriented transports such as stdio use the protocol's
    /// `notifications/cancelled` notification. HTTP overrides this method to
    /// close only the response stream belonging to the request, which is the
    /// whole cancellation on the 2026-07-28 protocol; on a 2025-11-25 session
    /// it also sends the notification, since a closed connection does not
    /// cancel there.
    async fn cancel_request(&mut self, request_id: &RequestId) -> Result<()> {
        self.send(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "notifications/cancelled",
                "params": {
                    "requestId": request_id,
                }
            })
            .to_string(),
        )
        .await
    }

    /// Whether this transport supports automatic session recovery.
    ///
    /// When true, the client will attempt to re-initialize and retry
    /// failed operations when the server returns a session expired error.
    ///
    /// Default: `false`.
    fn supports_session_recovery(&self) -> bool {
        false
    }
}
