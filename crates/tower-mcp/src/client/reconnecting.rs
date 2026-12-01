//! Opt-in client recovery: rebuild a lost connection from a factory and
//! retry a failed request only when that cannot run it twice (#1730).
//!
//! [`McpClient`] already recovers in place from a legacy HTTP session expiry.
//! It cannot recover when the transport itself is gone: a stdio child exits,
//! an HTTP server restarts and the session cannot be re-established on the
//! old transport, a connection closes for good. [`ReconnectingClient`] holds
//! the live client and a factory that builds a new one, and swaps the new one
//! in when a call fails with session loss.
//!
//! # Example
//!
//! ```rust,no_run
//! use tower_mcp::client::{McpClient, ReconnectingClient, StdioClientTransport};
//!
//! # async fn example() -> Result<(), tower_mcp::BoxError> {
//! let client = ReconnectingClient::builder(|| async {
//!     // Every call starts a new server process and runs a new handshake.
//!     let client = McpClient::connect(StdioClientTransport::spawn("my-mcp-server", &[]).await?).await?;
//!     client.initialize("my-client", "1.0.0").await?;
//!     Ok(client)
//! })
//! .connect()
//! .await?;
//!
//! // Rebuilt and retried on a lost connection when the request was not sent;
//! // returned as is when it may have run.
//! let tools = client.call(|client| async move { client.list_tools().await }).await?;
//! # let _ = tools;
//! # Ok(())
//! # }
//! ```

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use tokio::sync::{Mutex, watch};

use super::McpClient;
use crate::error::{Delivery, Error, Result};

type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;
type Factory = Arc<dyn Fn() -> BoxFuture<Result<McpClient>> + Send + Sync>;
type BeforePublish = Arc<dyn Fn(Arc<McpClient>) -> BoxFuture<Result<()>> + Send + Sync>;

/// Default pause before retrying a request the server refused with HTTP 429
/// or 503.
pub const DEFAULT_TRANSIENT_RETRY_DELAY: Duration = Duration::from_millis(500);

/// An [`McpClient`] that rebuilds itself from a factory when its connection
/// is lost (#1730).
///
/// Cloning shares the same client and rebuild state.
///
/// # Rebuilding
///
/// [`call`](Self::call) rebuilds the client when an operation fails with
/// [`Error::is_session_lost`]. Rebuilds are serialized: callers that saw the
/// same loss share one rebuild, and a caller that arrives after it reuses the
/// new client.
///
/// Before a new client is published, and so before any caller can see it:
///
/// 1. the legacy resource subscriptions the old client tracked are restored
///    on it with [`McpClient::restore_subscriptions`], unless turned off with
///    [`ReconnectingClientBuilder::restore_subscriptions`]. A URI the new
///    session rejects is logged and dropped;
/// 2. the [`before_publish`](ReconnectingClientBuilder::before_publish) hook
///    runs.
///
/// A failure in either step, or in the factory, fails the rebuild and leaves
/// the old client in place.
///
/// The factory must target the same server and identity: subscriptions are
/// carried over as they are. A 2026-07-28 `subscriptions/listen` stream is
/// not replayed; watch [`subscribe_generation`](Self::subscribe_generation)
/// and reopen it on the new client.
///
/// # Retrying
///
/// An operation runs a second time, once, only when that cannot apply it
/// twice. See [`call`](Self::call).
#[derive(Clone)]
pub struct ReconnectingClient {
    inner: Arc<Inner>,
}

struct Inner {
    factory: Factory,
    before_publish: Option<BeforePublish>,
    restore_subscriptions: bool,
    transient_retry_delay: Duration,
    slot: RwLock<Slot>,
    rebuilding: Mutex<()>,
    generation_tx: watch::Sender<u64>,
}

struct Slot {
    client: Arc<McpClient>,
    generation: u64,
}

impl std::fmt::Debug for ReconnectingClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReconnectingClient")
            .field("generation", &self.generation())
            .field("restore_subscriptions", &self.inner.restore_subscriptions)
            .field("transient_retry_delay", &self.inner.transient_retry_delay)
            .finish_non_exhaustive()
    }
}

/// Builder for [`ReconnectingClient`].
pub struct ReconnectingClientBuilder {
    factory: Factory,
    before_publish: Option<BeforePublish>,
    restore_subscriptions: bool,
    transient_retry_delay: Duration,
}

impl std::fmt::Debug for ReconnectingClientBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReconnectingClientBuilder")
            .field("before_publish", &self.before_publish.is_some())
            .field("restore_subscriptions", &self.restore_subscriptions)
            .field("transient_retry_delay", &self.transient_retry_delay)
            .finish_non_exhaustive()
    }
}

impl ReconnectingClient {
    /// Start building a client from `factory`.
    ///
    /// Each call to `factory` must build a new transport and return a client
    /// that has completed its handshake (`initialize` or `discover`). A
    /// rebuild that reused the old transport could inherit the state that
    /// failed.
    pub fn builder<F, Fut>(factory: F) -> ReconnectingClientBuilder
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<McpClient>> + Send + 'static,
    {
        ReconnectingClientBuilder {
            factory: Arc::new(move || Box::pin(factory())),
            before_publish: None,
            restore_subscriptions: true,
            transient_retry_delay: DEFAULT_TRANSIENT_RETRY_DELAY,
        }
    }

    /// The current client.
    ///
    /// Cloned out rather than borrowed, so a rebuild can swap it without
    /// waiting for callers. A caller holding an old client keeps it until it
    /// drops it.
    pub fn client(&self) -> Arc<McpClient> {
        self.slot().client.clone()
    }

    /// How many times the client has been replaced. Starts at 0.
    pub fn generation(&self) -> u64 {
        self.slot().generation
    }

    /// Observe replacements. The value is the new generation.
    ///
    /// Long-lived work bound to one client, such as a 2026-07-28
    /// `subscriptions/listen` stream, should reopen on
    /// [`client`](Self::client) when it changes.
    pub fn subscribe_generation(&self) -> watch::Receiver<u64> {
        self.inner.generation_tx.subscribe()
    }

    /// Rebuild the client, unless it was already replaced after generation
    /// `seen`.
    ///
    /// Pass the [`generation`](Self::generation) read before the request
    /// that failed. When another caller already rebuilt since then, this
    /// returns `Ok` without building, and [`client`](Self::client) returns
    /// that caller's client.
    pub async fn reconnect(&self, seen: u64) -> Result<()> {
        let _rebuilding = self.inner.rebuilding.lock().await;
        if self.generation() != seen {
            tracing::debug!(
                seen,
                current = self.generation(),
                "client already rebuilt; reusing it"
            );
            return Ok(());
        }
        tracing::info!(generation = seen, "rebuilding lost MCP client");
        let fresh = Arc::new((self.inner.factory)().await?);

        if self.inner.restore_subscriptions {
            let tracked = self.client().subscriptions();
            if !tracked.is_empty() {
                let report = fresh.restore_subscriptions(&tracked).await?;
                for rejected in &report.rejected {
                    tracing::warn!(
                        uri = %rejected.uri,
                        error = %rejected.error,
                        "rebuilt client's server rejected a resource subscription; it is no longer tracked"
                    );
                }
            }
        }
        if let Some(hook) = &self.inner.before_publish {
            hook(fresh.clone()).await?;
        }

        let generation = {
            let mut slot = self.inner.slot.write().unwrap_or_else(|e| e.into_inner());
            slot.client = fresh;
            slot.generation += 1;
            slot.generation
        };
        self.inner.generation_tx.send_replace(generation);
        tracing::info!(generation, "rebuilt MCP client");
        Ok(())
    }

    /// Run `op` on the current client, rebuilding and retrying once when that
    /// is safe.
    ///
    /// When `op` fails:
    ///
    /// - On [`Error::is_session_lost`], the client is rebuilt. If the rebuild
    ///   fails, the original error is returned and the rebuild error logged.
    /// - On HTTP 429 or 503, the client is kept and `op` is retried after
    ///   [`transient_retry_delay`](ReconnectingClientBuilder::transient_retry_delay).
    /// - Otherwise the error is returned.
    ///
    /// `op` runs a second time only when the first attempt cannot have been
    /// applied: [`Delivery::NotSent`], or [`Delivery::Rejected`] because the
    /// server refused the session or the request ([`Error::SessionExpired`],
    /// HTTP 404, 410, 429, 503, or a not-initialized answer). A request whose
    /// outcome is [`Delivery::Unknown`] is never replayed: the client is
    /// still rebuilt on session loss, and the error is returned so the caller
    /// can decide. Use [`call_idempotent`](Self::call_idempotent) for
    /// operations that are safe to repeat.
    ///
    /// At most one retry is made, and its result is returned as is.
    pub async fn call<T, F, Fut>(&self, op: F) -> Result<T>
    where
        F: Fn(Arc<McpClient>) -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        self.run(op, false).await
    }

    /// As [`call`](Self::call), and also replays an operation whose outcome
    /// is [`Delivery::Unknown`] after a rebuild.
    ///
    /// Only for operations that are safe to apply twice, such as reads and
    /// tools the caller knows are idempotent.
    pub async fn call_idempotent<T, F, Fut>(&self, op: F) -> Result<T>
    where
        F: Fn(Arc<McpClient>) -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        self.run(op, true).await
    }

    async fn run<T, F, Fut>(&self, op: F, idempotent: bool) -> Result<T>
    where
        F: Fn(Arc<McpClient>) -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let (client, seen) = {
            let slot = self.slot();
            (slot.client.clone(), slot.generation)
        };
        let error = match op(client).await {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        let replay =
            replay_safe(&error) || (idempotent && error.delivery() == Some(Delivery::Unknown));

        if error.is_session_lost() {
            if let Err(rebuild) = self.reconnect(seen).await {
                tracing::warn!(error = %rebuild, "rebuilding the MCP client failed");
                return Err(error);
            }
        } else if is_transient(&error) {
            tokio::time::sleep(self.inner.transient_retry_delay).await;
        } else {
            return Err(error);
        }
        if !replay {
            return Err(error);
        }
        op(self.client()).await
    }

    fn slot(&self) -> std::sync::RwLockReadGuard<'_, Slot> {
        self.inner.slot.read().unwrap_or_else(|e| e.into_inner())
    }
}

impl ReconnectingClientBuilder {
    /// Run `hook` on each rebuilt client before it is published.
    ///
    /// It runs after subscriptions are restored, and no caller can see the
    /// new client until it returns. Use it to refetch state that belongs to
    /// the connection, such as the tool list. An error fails the rebuild and
    /// keeps the old client. It does not run for the first client.
    pub fn before_publish<F, Fut>(mut self, hook: F) -> Self
    where
        F: Fn(Arc<McpClient>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.before_publish = Some(Arc::new(move |client| Box::pin(hook(client))));
        self
    }

    /// Whether a rebuild restores the old client's legacy resource
    /// subscriptions. Default `true`.
    pub fn restore_subscriptions(mut self, restore: bool) -> Self {
        self.restore_subscriptions = restore;
        self
    }

    /// Pause before retrying a request refused with HTTP 429 or 503.
    /// Default [`DEFAULT_TRANSIENT_RETRY_DELAY`].
    pub fn transient_retry_delay(mut self, delay: Duration) -> Self {
        self.transient_retry_delay = delay;
        self
    }

    /// Build the first client through the factory.
    pub async fn connect(self) -> Result<ReconnectingClient> {
        let client = (self.factory)().await?;
        let (generation_tx, _) = watch::channel(0);
        Ok(ReconnectingClient {
            inner: Arc::new(Inner {
                factory: self.factory,
                before_publish: self.before_publish,
                restore_subscriptions: self.restore_subscriptions,
                transient_retry_delay: self.transient_retry_delay,
                slot: RwLock::new(Slot {
                    client: Arc::new(client),
                    generation: 0,
                }),
                rebuilding: Mutex::new(()),
                generation_tx,
            }),
        })
    }
}

/// Whether the server refused the request with a status worth one retry on
/// the same connection.
fn is_transient(error: &Error) -> bool {
    error.delivery() == Some(Delivery::Rejected) && matches!(error.http_status(), Some(429 | 503))
}

/// Whether the failed attempt cannot have been applied, so running it again
/// cannot apply it twice.
fn replay_safe(error: &Error) -> bool {
    match error.delivery() {
        Some(Delivery::NotSent) => true,
        Some(Delivery::Rejected) => error.is_session_lost() || is_transient(error),
        Some(_) => false,
        None => matches!(error, Error::SessionExpired),
    }
}

#[cfg(test)]
#[path = "reconnecting/tests.rs"]
mod tests;
