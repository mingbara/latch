//! Periodic session cleanup and pruning of authentication rate limits.

use std::{convert::Infallible, time::Duration};

use tracing::Instrument;
use uuid::Uuid;

use crate::auth;

/// Periodically prune inactive rate counters and a bounded batch of expired sessions.
pub(super) async fn maintain_sessions(
    sessions: auth::Sessions,
    limits: auth::AuthLimits,
) -> Infallible {
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
        limits.prune();
        let span = tracing::info_span!("session_cleanup", run_id=%Uuid::new_v4(), trace_id=%Uuid::new_v4());
        async {
            match sessions.cleanup_expired().await {
                Ok(removed) => tracing::info!(removed, "expired sessions removed"),
                Err(_) => tracing::warn!(
                    operation = "session_cleanup",
                    outcome = "failure",
                    "session cleanup failed"
                ),
            }
        }
        .instrument(span)
        .await;
    }
}
