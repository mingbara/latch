//! Periodic session cleanup and pruning of authentication rate limits.

use std::{convert::Infallible, time::Duration};

use tokio::time::{Instant, timeout};
use tracing::Instrument;
use uuid::Uuid;

use crate::{auth, database::read::error_code};

/// Maximum rows deleted by one statement.
const BATCH_SIZE: i64 = 500;
/// Maximum delete statements attempted per run.
const MAX_BATCHES: u32 = 4;
/// Shared time budget for batch deletion and backlog measurement.
const RUN_BUDGET: Duration = Duration::from_secs(5);

/// Counts only deletion statements whose successful results were received.
#[derive(Default)]
struct CleanupProgress {
    /// Total rows removed by confirmed statements.
    removed: u64,
    /// Number of confirmed delete statements.
    batches: u32,
}

/// Periodically prune inactive rate counters and expired sessions.
pub(super) async fn maintain_sessions(
    sessions: auth::Sessions,
    limits: auth::AuthLimits,
) -> Infallible {
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
        limits.prune();
        let span = tracing::info_span!("session_cleanup", run_id=%Uuid::new_v4(), trace_id=%Uuid::new_v4());
        cleanup(&sessions).instrument(span).await;
    }
}

/// Run one bounded cleanup pass and report confirmed progress and remaining backlog.
async fn cleanup(sessions: &auth::Sessions) {
    let started = Instant::now();
    let mut progress = CleanupProgress::default();
    let result = timeout(RUN_BUDGET, drain(sessions, &mut progress)).await;
    let duration_ms = started.elapsed().as_secs_f64() * 1000.0;
    let CleanupProgress { removed, batches } = progress;
    let code = match result {
        Ok(Ok(oldest_expired_age_secs)) => {
            tracing::info!(
                operation = "session_cleanup",
                outcome = "success",
                error_code = "none",
                removed,
                batches,
                duration_ms,
                backlog = if oldest_expired_age_secs.is_some() {
                    "present"
                } else {
                    "empty"
                },
                oldest_expired_age_secs,
                "session cleanup completed"
            );
            return;
        }
        Ok(Err(error)) => error_code(&error),
        Err(_) => "deadline_exceeded",
    };
    tracing::warn!(
        operation = "session_cleanup",
        outcome = "error",
        error_code = code,
        removed,
        batches,
        duration_ms,
        backlog = "unknown",
        "session cleanup failed"
    );
}

/// Drain full batches up to the cap and sample the oldest expiry, including locked rows.
async fn drain(
    sessions: &auth::Sessions,
    progress: &mut CleanupProgress,
) -> Result<Option<f64>, sqlx::Error> {
    for _ in 0..MAX_BATCHES {
        let removed = sessions.cleanup_expired(BATCH_SIZE).await?;
        progress.removed += removed;
        progress.batches += 1;
        if removed < BATCH_SIZE as u64 {
            break;
        }
    }
    sessions.oldest_expired_age().await
}

#[cfg(test)]
#[path = "../../tests/common/mod.rs"]
mod common;

#[cfg(test)]
mod tests {
    //! Real store regression checks for bounded deletion and locked rows.

    use sqlx::postgres::PgPoolOptions;

    use super::{
        common::{TestResult, with_test_database},
        *,
    };

    #[tokio::test]
    async fn cleanup_caps_each_run_and_reports_expired_rows_even_when_locked() -> TestResult {
        with_test_database(|options| async move {
            let pool = PgPoolOptions::new().connect_with(options).await?;
            crate::database::initialize(&pool).await?;
            // 2001 expired sessions exceed the four-batch cap by one. Keep a live
            // row and lock the oldest expired row so this pass must skip it.
            sqlx::query(
                "INSERT INTO tower_sessions.session (id, data, expiry_date)
                 SELECT i::text, ''::bytea, now() - (2002 - i) * interval '1 second'
                 FROM generate_series(1, 2001) AS i
                 UNION ALL SELECT 'live', ''::bytea, now() + interval '1 hour'",
            )
            .execute(&pool)
            .await?;
            let mut blocker = pool.begin().await?;
            sqlx::query("SELECT id FROM tower_sessions.session WHERE id = '1' FOR UPDATE")
                .fetch_one(&mut *blocker)
                .await?;

            let sessions = auth::Sessions::new(pool.clone(), false);
            let mut progress = CleanupProgress::default();
            let oldest = timeout(RUN_BUDGET, drain(&sessions, &mut progress)).await??;
            assert_eq!(progress.batches, 4);
            assert_eq!(progress.removed, 2000);
            assert!(oldest.is_some_and(|seconds| seconds >= 2001.0));

            let mut progress = CleanupProgress::default();
            let oldest = timeout(RUN_BUDGET, drain(&sessions, &mut progress)).await??;
            assert_eq!(progress.batches, 1);
            assert_eq!(progress.removed, 0);
            assert!(oldest.is_some());

            blocker.rollback().await?;
            let mut progress = CleanupProgress::default();
            let oldest = timeout(RUN_BUDGET, drain(&sessions, &mut progress)).await??;
            assert_eq!(progress.removed, 1);
            assert_eq!(oldest, None);
            let remaining: Vec<String> =
                sqlx::query_scalar("SELECT id FROM tower_sessions.session")
                    .fetch_all(&pool)
                    .await?;
            assert_eq!(remaining, ["live"]);
            Ok(())
        })
        .await
    }
}
