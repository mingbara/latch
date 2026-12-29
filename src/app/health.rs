//! Readiness endpoint for probing PostgreSQL connectivity.

use std::time::{Duration, Instant};

use axum::{Json, extract::State};
use serde::Serialize;
use sqlx::PgPool;
use tokio::time::timeout;
use utoipa::ToSchema;

use crate::error::HttpError;

use super::database::ACQUIRE_TIMEOUT;

/// Maximum time to wait for the readiness probe query.
const QUERY_TIMEOUT: Duration = Duration::from_secs(3);

/// Successful readiness probe response.
#[derive(Serialize, ToSchema)]
pub(super) struct ReadyResponse {
    /// Current readiness status.
    status: Readiness,
}

/// The status returned when PostgreSQL passes the probe.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
enum Readiness {
    /// PostgreSQL accepted and executed the probe query.
    Ready,
}

/// Probe PostgreSQL within separate connection and query deadlines.
///
/// Reports a sanitized service-unavailable response if either step fails.
/// Schema compatibility is checked separately at startup.
pub(super) async fn ready(State(pool): State<PgPool>) -> Result<Json<ReadyResponse>, HttpError> {
    let started = Instant::now();
    let Ok(Ok(mut connection)) = timeout(ACQUIRE_TIMEOUT, pool.acquire()).await else {
        tracing::warn!(
            operation = "readiness",
            phase = "acquire",
            acquire_duration_ms = started.elapsed().as_millis() as u64,
            "database check failed"
        );
        return Err(HttpError::DatabaseUnavailable);
    };
    let acquire_duration_ms = started.elapsed().as_millis() as u64;
    let query_started = Instant::now();
    let result = timeout(
        QUERY_TIMEOUT,
        sqlx::query("SELECT 1").execute(&mut *connection),
    )
    .await;
    let query_duration_ms = query_started.elapsed().as_millis() as u64;
    if !matches!(result, Ok(Ok(_))) {
        tracing::warn!(
            operation = "readiness",
            phase = "query",
            acquire_duration_ms,
            query_duration_ms,
            "database check failed"
        );
        return Err(HttpError::DatabaseUnavailable);
    }
    tracing::info!(
        operation = "readiness",
        acquire_duration_ms,
        query_duration_ms,
        "database check completed"
    );
    Ok(Json(ReadyResponse {
        status: Readiness::Ready,
    }))
}
