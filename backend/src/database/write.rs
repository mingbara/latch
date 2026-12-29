//! Bounded PostgreSQL write retries and commit outcome classification.

use std::{future::Future, time::Duration};

use sqlx::{Connection, PgConnection, PgPool, Postgres, Transaction, pool::PoolConnection};
use tokio::time::{Instant, sleep_until, timeout_at};
use uuid::Uuid;

use super::read::error_code;

/// The number of additional attempts allowed after a confirmed abort.
const MAX_RETRIES: u32 = 2;

/// Terminal persistence failures shared by database writes.
pub(crate) enum WriteError {
    /// The write failed before commit or was aborted.
    Unavailable,
    /// The database did not confirm whether the commit succeeded.
    OutcomeUnknown,
}

/// The outcome of a failed transaction attempt and whether it permits a retry.
pub(crate) enum AttemptError {
    /// PostgreSQL aborted the transaction with a retryable error.
    RolledBack,
    /// A terminal error for this write.
    Rejected(
        /// The error returned without replaying the operation.
        WriteError,
    ),
}

/// Acquire one pooled connection within the write deadline and report pool wait.
pub(crate) async fn acquire_write(
    pool: &PgPool,
    deadline: Instant,
) -> Result<PoolConnection<Postgres>, AttemptError> {
    observe_start("database.write_acquire", deadline, pool.acquire()).await
}

/// Start a transaction on the supplied connection and report BEGIN time.
pub(crate) async fn begin_write<'a>(
    connection: &'a mut PgConnection,
    deadline: Instant,
    statement: &'static str,
) -> Result<Transaction<'a, Postgres>, AttemptError> {
    observe_start(
        "database.write_begin",
        deadline,
        connection.begin_with(statement),
    )
    .await
}

/// Bound and time a transaction startup phase while retaining safe failure details.
async fn observe_start<T>(
    operation: &'static str,
    deadline: Instant,
    future: impl Future<Output = Result<T, sqlx::Error>>,
) -> Result<T, AttemptError> {
    let started = Instant::now();
    let result = timeout_at(deadline, future).await;
    let duration_ms = started.elapsed().as_secs_f64() * 1000.0;
    let code = match result {
        Ok(Ok(value)) => {
            tracing::info!(
                operation,
                duration_ms,
                outcome = "success",
                "database transaction startup step completed"
            );
            return Ok(value);
        }
        Ok(Err(error)) => error_code(&error),
        Err(_) => "deadline_exceeded",
    };
    tracing::warn!(
        operation,
        duration_ms,
        outcome = "error",
        error_code = code,
        "database transaction startup step failed"
    );
    Err(AttemptError::Rejected(WriteError::Unavailable))
}

/// Report a statement deadline without replaying the attempt.
pub(crate) fn statement_timeout(_: tokio::time::error::Elapsed) -> AttemptError {
    report_failure("statement", "deadline_exceeded");
    AttemptError::Rejected(WriteError::Unavailable)
}

/// Commit only successful changes and confirm rollback before allowing a retry.
pub(crate) async fn finish_write<T>(
    tx: sqlx::Transaction<'_, sqlx::Postgres>,
    write: Result<Option<T>, sqlx::Error>,
    deadline: Instant,
) -> Result<Option<T>, AttemptError> {
    match write {
        Ok(Some(value)) => {
            commit_write(tx, deadline).await?;
            Ok(Some(value))
        }
        Ok(None) => Ok(None),
        Err(error) => Err(rollback_write(tx, &error, deadline).await),
    }
}

/// Confirms a successful commit or classifies a failed commit for the retry loop.
pub(crate) async fn commit_write(
    tx: sqlx::Transaction<'_, sqlx::Postgres>,
    deadline: Instant,
) -> Result<(), AttemptError> {
    if Instant::now() >= deadline {
        report_failure("commit", "deadline_exceeded");
        return Err(AttemptError::Rejected(WriteError::Unavailable));
    }
    match timeout_at(deadline, tx.commit()).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(commit_failure(&error)),
        Err(_) => {
            report_failure("commit", "deadline_exceeded");
            Err(AttemptError::Rejected(WriteError::OutcomeUnknown))
        }
    }
}

/// Confirms rollback for retryable statement failures before allowing replay.
pub(crate) async fn rollback_write(
    tx: sqlx::Transaction<'_, sqlx::Postgres>,
    error: &sqlx::Error,
    deadline: Instant,
) -> AttemptError {
    report_failure("statement", error_code(error));
    let code = error.as_database_error().and_then(|error| error.code());
    if retryable(code.as_deref()) && cancel_write(tx, deadline).await.is_ok() {
        return AttemptError::RolledBack;
    }
    AttemptError::Rejected(WriteError::Unavailable)
}

/// Confirm rollback within the write deadline, logging any failure safely.
pub(crate) async fn cancel_write(
    tx: Transaction<'_, Postgres>,
    deadline: Instant,
) -> Result<(), AttemptError> {
    let code = match timeout_at(deadline, tx.rollback()).await {
        Ok(Ok(())) => return Ok(()),
        Ok(Err(error)) => error_code(&error),
        Err(_) => "deadline_exceeded",
    };
    report_failure("rollback", code);
    Err(AttemptError::Rejected(WriteError::Unavailable))
}

/// Classifies commit errors according to whether PostgreSQL confirmed the outcome.
///
/// A connection failure can occur after the server commits. Treat that outcome
/// as [`WriteError::OutcomeUnknown`] so the retry loop does not replay the write.
fn commit_failure(error: &sqlx::Error) -> AttemptError {
    report_failure("commit", error_code(error));
    let code = error.as_database_error().and_then(|error| error.code());
    match code.as_deref() {
        code if retryable(code) => AttemptError::RolledBack,
        // Constraint failures and known invalid transaction states reject COMMIT.
        Some(code) if code.starts_with("23") || code.starts_with("25") => {
            AttemptError::Rejected(WriteError::Unavailable)
        }
        _ => AttemptError::Rejected(WriteError::OutcomeUnknown),
    }
}

/// Emit only the fixed phase and diagnostic code for a failed database write.
fn report_failure(phase: &'static str, error_code: &'static str) {
    tracing::warn!(
        operation = "database.write_step",
        phase,
        outcome = "error",
        error_code,
        "database write step failed"
    );
}

/// Recognizes PostgreSQL serialization failure and deadlock SQLSTATEs.
fn retryable(code: Option<&str>) -> bool {
    matches!(code, Some("40001" | "40P01"))
}

/// Applies bounded backoff with jitter to confirmed retryable transaction aborts.
///
/// The first attempt and every retry share the same deadline. The final
/// trace records the total duration and retry count without credential data.
///
/// # Errors
///
/// Returns the terminal write error or an unavailable error when the
/// retry limit or deadline is reached.
pub(crate) async fn retry_write<T, Fut>(
    operation: &'static str,
    deadline: Instant,
    mut attempt: impl FnMut() -> Fut,
) -> Result<T, WriteError>
where
    Fut: Future<Output = Result<T, AttemptError>>,
{
    let started = Instant::now();
    let mut retry_count = 0;
    let result = loop {
        if Instant::now() >= deadline {
            break Err(WriteError::Unavailable);
        }

        match attempt().await {
            Ok(user) => break Ok(user),
            Err(AttemptError::Rejected(error)) => break Err(error),
            Err(AttemptError::RolledBack) if retry_count < MAX_RETRIES => {
                let base_ms = 10u64 << retry_count;
                let jitter_ms = u64::from(Uuid::new_v4().as_bytes()[0]) % base_ms;
                let wake_at = Instant::now() + Duration::from_millis(base_ms + jitter_ms);
                if wake_at >= deadline {
                    break Err(WriteError::Unavailable);
                }
                sleep_until(wake_at).await;
                retry_count += 1;
            }
            Err(AttemptError::RolledBack) => break Err(WriteError::Unavailable),
        }
    };

    let duration_ms = started.elapsed().as_millis() as u64;
    if matches!(result, Err(WriteError::OutcomeUnknown)) {
        tracing::warn!(
            operation,
            outcome = "outcome_unknown",
            error_code = "outcome_unknown",
            duration_ms,
            retry_count,
            "could not confirm database commit"
        );
    } else {
        tracing::info!(
            operation,
            outcome = if result.is_ok() {
                "completed"
            } else {
                "failure"
            },
            duration_ms,
            retry_count,
            "database transaction completed"
        );
    }
    result
}

#[cfg(test)]
mod tests {
    //! Simulate a lost commit response to check retry safety.

    use std::future::ready;

    use super::*;

    #[tokio::test]
    async fn an_unconfirmed_commit_is_never_replayed() {
        let mut attempts = 0;
        let result: Result<(), WriteError> =
            retry_write("register", Instant::now() + Duration::from_secs(1), || {
                attempts += 1;
                let disconnect = sqlx::Error::Io(std::io::ErrorKind::ConnectionReset.into());
                ready(Err(commit_failure(&disconnect)))
            })
            .await;
        assert!(matches!(result, Err(WriteError::OutcomeUnknown)));
        assert_eq!(attempts, 1);
    }
}
