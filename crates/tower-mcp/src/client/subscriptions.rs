//! Acknowledged legacy resource subscriptions, and replaying them on a new
//! session (#1731).
//!
//! On protocols before 2026-07-28, a `resources/subscribe` belongs to a
//! server session. When that session is lost, the subscriptions go with it.
//! The client records each URI the server acknowledged, so it can subscribe
//! again on a replacement session: automatically during HTTP session
//! recovery, or on a new client through
//! [`McpClient::restore_subscriptions`](super::McpClient::restore_subscriptions).

use std::collections::BTreeMap;
use std::sync::Mutex;

use crate::error::{Delivery, Error};

/// The outcome of replaying resource subscriptions on a session.
///
/// Returned by
/// [`McpClient::restore_subscriptions`](super::McpClient::restore_subscriptions).
/// A replay that loses its connection returns an error instead, so a report
/// always describes a replay that ran to the end.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct RestoreReport {
    /// URIs the session acknowledged, in the order they were replayed.
    pub restored: Vec<String>,
    /// URIs the session rejected, with the server's error. They are not
    /// tracked by the client.
    pub rejected: Vec<RejectedSubscription>,
}

impl RestoreReport {
    /// Whether every URI was restored.
    pub fn is_complete(&self) -> bool {
        self.rejected.is_empty()
    }
}

/// A subscription the session refused during a replay.
#[derive(Debug)]
#[non_exhaustive]
pub struct RejectedSubscription {
    /// The resource URI.
    pub uri: String,
    /// The server's error.
    pub error: Error,
}

/// Whether a failed `resources/subscribe` is the server refusing this one
/// URI, as opposed to the connection or session failing.
///
/// Only a JSON-RPC error the server answered counts. An HTTP status failure
/// says nothing about the URI, and an unknown outcome or session loss means
/// the replay cannot continue on this session.
pub(crate) fn is_rejection(error: &Error) -> bool {
    matches!(error, Error::JsonRpc(_))
        && error.delivery() == Some(Delivery::Rejected)
        && error.http_status().is_none()
        && !error.is_session_lost()
}

/// Per-connection set of acknowledged subscriptions.
///
/// Each entry carries the sequence number of its latest acknowledgment, so a
/// replay that sees a rejection removes the entry only if nothing
/// acknowledged it again in the meantime.
#[derive(Debug, Default)]
pub(crate) struct SubscriptionSet {
    inner: Mutex<Entries>,
}

#[derive(Debug, Default)]
struct Entries {
    acknowledged: BTreeMap<String, u64>,
    next_sequence: u64,
}

impl SubscriptionSet {
    /// Record an acknowledged subscription.
    pub(crate) fn acknowledge(&self, uri: &str) {
        let mut entries = self.lock();
        entries.next_sequence += 1;
        let sequence = entries.next_sequence;
        entries.acknowledged.insert(uri.to_string(), sequence);
    }

    /// Forget a subscription.
    pub(crate) fn remove(&self, uri: &str) {
        self.lock().acknowledged.remove(uri);
    }

    /// Forget a subscription a replay saw rejected, unless it was
    /// acknowledged again after `sequence`.
    pub(crate) fn remove_if_unchanged(&self, uri: &str, sequence: u64) {
        let mut entries = self.lock();
        if entries.acknowledged.get(uri) == Some(&sequence) {
            entries.acknowledged.remove(uri);
        }
    }

    /// Tracked URIs, sorted.
    pub(crate) fn uris(&self) -> Vec<String> {
        self.lock().acknowledged.keys().cloned().collect()
    }

    /// Tracked URIs with their acknowledgment sequence, sorted by URI.
    pub(crate) fn snapshot(&self) -> Vec<(String, u64)> {
        self.lock()
            .acknowledged
            .iter()
            .map(|(uri, sequence)| (uri.clone(), *sequence))
            .collect()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Entries> {
        // The guarded data is a plain map; a panic while holding the lock
        // cannot leave it half-updated.
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::JsonRpcError;

    #[test]
    fn a_rejection_needs_a_server_answer() {
        let answered = Error::JsonRpc(JsonRpcError::invalid_params("no such resource"));
        assert!(is_rejection(&answered));

        let status_only = Error::JsonRpc(
            JsonRpcError::internal_error("forbidden").with_delivery(Delivery::Rejected, Some(403)),
        );
        assert!(!is_rejection(&status_only));

        let unknown = Error::JsonRpc(
            JsonRpcError::internal_error("bad gateway").with_delivery(Delivery::Unknown, Some(502)),
        );
        assert!(!is_rejection(&unknown));

        assert!(!is_rejection(&Error::SessionExpired));
        assert!(!is_rejection(&Error::Transport(
            crate::error::client_messages::CONNECTION_CLOSED.into()
        )));
    }

    #[test]
    fn a_reacknowledged_entry_survives_a_stale_rejection() {
        let set = SubscriptionSet::default();
        set.acknowledge("file:///a");
        let snapshot = set.snapshot();
        set.acknowledge("file:///a");
        set.remove_if_unchanged("file:///a", snapshot[0].1);
        assert_eq!(set.uris(), vec!["file:///a".to_string()]);

        let snapshot = set.snapshot();
        set.remove_if_unchanged("file:///a", snapshot[0].1);
        assert!(set.uris().is_empty());
    }
}
