//! Structured diagnostics for pooled PostgreSQL reads.

use std::time::Instant;

use sqlx::{PgConnection, PgPool};

/// Acquire one connection and measure a single statement or read transaction.
///
/// The callback controls any transaction and returns its original `SQLx` result.
/// Pool acquisition and callback durations are recorded in fractional milliseconds.
/// An acquire failure is recorded with zero query time. Events inherit the
/// caller's tracing context and contain only static labels and timings.
///
/// # Errors
///
/// Propagates the original pool acquisition or callback error.
pub(crate) async fn observe_read<T>(
    pool: &PgPool,
    operation: &'static str,
    read: impl AsyncFnOnce(&mut PgConnection) -> Result<T, sqlx::Error>,
) -> Result<T, sqlx::Error> {
    let acquire_started = Instant::now();
    let connection = pool.acquire().await;
    let pool_wait_ms = acquire_started.elapsed().as_secs_f64() * 1000.0;
    let (result, query_ms) = match connection {
        Ok(mut connection) => {
            let query_started = Instant::now();
            let result = read(&mut connection).await;
            (result, query_started.elapsed().as_secs_f64() * 1000.0)
        }
        Err(error) => (Err(error), 0.0),
    };

    match &result {
        Ok(_) => tracing::info!(
            operation,
            pool_wait_ms,
            query_ms,
            outcome = "success",
            error_code = "none",
            "database read completed"
        ),
        Err(error) => tracing::warn!(
            operation,
            pool_wait_ms,
            query_ms,
            outcome = "error",
            error_code = error_code(error),
            "database read failed"
        ),
    }

    result
}

/// Map a `SQLx` failure to a fixed diagnostic label without exposing error text.
fn error_code(error: &sqlx::Error) -> &'static str {
    match error {
        sqlx::Error::PoolTimedOut => "pool_timeout",
        sqlx::Error::PoolClosed
        | sqlx::Error::Io(_)
        | sqlx::Error::Tls(_)
        | sqlx::Error::Protocol(_)
        | sqlx::Error::WorkerCrashed => "connection",
        sqlx::Error::ColumnIndexOutOfBounds { .. }
        | sqlx::Error::ColumnNotFound(_)
        | sqlx::Error::ColumnDecode { .. }
        | sqlx::Error::Decode(_) => "decode",
        sqlx::Error::Database(error) => postgres_error_code(error.code().as_deref()),
        _ => "sql_error",
    }
}

/// Classify a PostgreSQL SQLSTATE using the conditions relevant to pooled reads.
fn postgres_error_code(code: Option<&str>) -> &'static str {
    match code {
        Some("57014") => "query_canceled",
        // These reads do not use NOWAIT, the other common source of this SQLSTATE.
        Some("55P03") => "lock_timeout",
        Some("57P01" | "57P02" | "57P03") => "connection",
        Some(code) if code.starts_with("08") => "connection",
        _ => "sql_error",
    }
}

#[cfg(test)]
mod tests {
    //! Checks diagnostic labels without requiring driver messages or a database.

    use super::*;

    #[test]
    fn distinguishes_pool_decode_connection_and_other_errors() {
        for (error, expected) in [
            (sqlx::Error::PoolTimedOut, "pool_timeout"),
            (sqlx::Error::PoolClosed, "connection"),
            (
                sqlx::Error::Io(std::io::ErrorKind::ConnectionReset.into()),
                "connection",
            ),
            (sqlx::Error::ColumnNotFound("column".into()), "decode"),
            (sqlx::Error::RowNotFound, "sql_error"),
        ] {
            assert_eq!(error_code(&error), expected);
        }
    }

    #[test]
    fn distinguishes_postgres_cancellation_lock_connection_and_other_errors() {
        for (code, expected) in [
            (Some("57014"), "query_canceled"),
            (Some("55P03"), "lock_timeout"),
            (Some("08006"), "connection"),
            (Some("57P01"), "connection"),
            (Some("42P01"), "sql_error"),
            (None, "sql_error"),
        ] {
            assert_eq!(postgres_error_code(code), expected);
        }
    }
}
