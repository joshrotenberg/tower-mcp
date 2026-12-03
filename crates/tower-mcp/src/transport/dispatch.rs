//! Containing a panic to the request whose dispatch raised it.
//!
//! A transport that runs each request in its own task loses the response when
//! a handler panics: the task ends, nothing is written, and the client waits
//! for an answer that cannot arrive.

use std::fmt;
use std::future::Future;
use std::panic::AssertUnwindSafe;

use futures::FutureExt;

/// A request's dispatch panicked.
///
/// The `Display` text is fixed. It goes to the client when no
/// [`PanicPolicy`](crate::PanicPolicy) replaces it, so it never carries the
/// panic payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DispatchPanicked;

impl fmt::Display for DispatchPanicked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Request dispatch task panicked")
    }
}

/// Run a request's dispatch, reporting a panic instead of unwinding.
///
/// The payload is dropped unread: the process panic hook has already reported
/// it, and a redacted [`PanicPolicy`](crate::PanicPolicy) keeps it out of
/// tracing.
pub(crate) async fn catch_dispatch_panic<F: Future>(
    dispatch: F,
) -> Result<F::Output, DispatchPanicked> {
    // AssertUnwindSafe: the dispatch owns its service clone and is dropped
    // with it, so nothing here observes state the panic left behind.
    AssertUnwindSafe(dispatch)
        .catch_unwind()
        .await
        .map_err(|_| {
            tracing::error!("{DispatchPanicked}");
            DispatchPanicked
        })
}
