//! Router composition and server lifecycle.

use std::{
    future::IntoFuture,
    io,
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    extract::{MatchedPath, Request, State},
    http::{HeaderValue, header::CACHE_CONTROL},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use serde_json::json;
use sqlx::{
    ConnectOptions, PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use thiserror::Error;
use tokio::{
    net::TcpListener,
    signal,
    sync::oneshot,
    time::{timeout, timeout_at},
};
use tracing::Instrument;
use uuid::Uuid;

use crate::{
    auth,
    config::{Config, ConfigError, DEFAULT_HASH_CONCURRENCY, Environment, database_from_env},
    database,
    error::HttpError,
};

const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(1);
const QUERY_TIMEOUT: Duration = Duration::from_secs(3);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const DRAIN_TIMEOUT: Duration = Duration::from_secs(15);
const POOL_CLOSE_TIMEOUT: Duration = Duration::from_secs(3);
const REQUEST_ID_HEADER: &str = "x-request-id";

#[derive(Clone, Copy)]
pub(crate) struct RequestDeadline(pub(crate) Instant);

/// Startup and server runtime failures with safe diagnostic messages.
#[derive(Debug, Error)]
pub enum ServerError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error("database connection failed")]
    DatabaseConnection,
    #[error("database schema initialization failed: {0}")]
    DatabaseInitialize(#[source] database::DatabaseError),
    #[error("database schema verification failed: {0}")]
    DatabaseVerify(#[source] database::DatabaseError),
    #[error("HTTP listener failed to bind: {0}")]
    Bind(#[source] io::Error),
    #[error("HTTP server failed: {0}")]
    Serve(#[source] io::Error),
    #[error("shutdown signal listener failed: {0}")]
    Signal(#[source] io::Error),
    #[error("HTTP server shutdown exceeded its deadline")]
    DrainTimeout,
    #[error("database pool did not close before the shutdown deadline")]
    PoolCloseTimeout,
}

/// Apply the business and session schemas using the deployment database credentials.
///
/// # Errors
///
/// Returns an error if DATABASE_URL is invalid or schema initialization fails.
pub async fn migrate() -> Result<(), ServerError> {
    let pool = connect(database_from_env()?).await?;
    let migration = database::initialize(&pool)
        .await
        .map_err(ServerError::DatabaseInitialize);
    let close = close_pool(&pool).await;
    migration.and(close)
}

/// Verify dependencies, start the server and close the pool after graceful shutdown.
///
/// # Errors
///
/// Returns an error when a dependency cannot start, the HTTP server fails, or shutdown times out.
pub async fn serve(config: Config) -> Result<(), ServerError> {
    let options = config
        .database
        .options([("statement_timeout", "3s"), ("lock_timeout", "1s")]);
    let pool = connect(options).await?;
    let http = router_with_hash_concurrency(pool.clone(), &config.origin, config.hash_concurrency);
    let result = serve_with_pool(config.bind_addr, config.environment, &pool, http).await;
    let close = close_pool(&pool).await;
    result.and(close)
}

async fn connect(options: PgConnectOptions) -> Result<PgPool, ServerError> {
    PgPoolOptions::new()
        .acquire_timeout(ACQUIRE_TIMEOUT)
        .connect_with(options.disable_statement_logging())
        .await
        .map_err(|_| ServerError::DatabaseConnection)
}

async fn close_pool(pool: &PgPool) -> Result<(), ServerError> {
    timeout(POOL_CLOSE_TIMEOUT, pool.close())
        .await
        .map_err(|_| ServerError::PoolCloseTimeout)
}

async fn serve_with_pool(
    bind_addr: std::net::SocketAddr,
    environment: Environment,
    pool: &PgPool,
    http: Router,
) -> Result<(), ServerError> {
    match environment {
        Environment::Development => database::initialize(pool)
            .await
            .map_err(ServerError::DatabaseInitialize)?,
        Environment::Production => database::verify(pool)
            .await
            .map_err(ServerError::DatabaseVerify)?,
    };

    #[cfg(unix)]
    let mut terminate =
        signal::unix::signal(signal::unix::SignalKind::terminate()).map_err(ServerError::Signal)?;
    let listener = TcpListener::bind(bind_addr)
        .await
        .map_err(ServerError::Bind)?;
    tracing::info!(bind_addr = %listener.local_addr().map_err(ServerError::Bind)?, ?environment, "HTTP server ready");
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let server = axum::serve(listener, http)
        .with_graceful_shutdown(async {
            // Closing the sender also requests shutdown.
            let _ = shutdown_rx.await;
        })
        .into_future();
    tokio::pin!(server);

    let signal = async {
        #[cfg(unix)]
        {
            tokio::select! {
                result = signal::ctrl_c() => result,
                _ = terminate.recv() => Ok(()),
            }
        }
        #[cfg(not(unix))]
        signal::ctrl_c().await
    };
    let signal_result = tokio::select! {
        result = &mut server => return result.map_err(ServerError::Serve),
        result = signal => result.map_err(ServerError::Signal),
    };
    tracing::info!("HTTP server shutting down");
    drop(shutdown_tx);
    let drain_result = timeout(DRAIN_TIMEOUT, server)
        .await
        .map_err(|_| ServerError::DrainTimeout)?
        .map_err(ServerError::Serve);
    signal_result.and(drain_result)
}

/// Build the HTTP application around the shared PostgreSQL pool.
pub fn router(pool: PgPool, origin: &str) -> Router {
    router_with_hash_concurrency(pool, origin, DEFAULT_HASH_CONCURRENCY)
}

fn router_with_hash_concurrency(pool: PgPool, origin: &str, hash_concurrency: usize) -> Router {
    Router::new()
        .route("/ready", get(ready))
        .with_state(pool.clone())
        .merge(auth::router(
            auth::PgRegistration(pool),
            auth::PasswordHasher::new(hash_concurrency),
            origin,
        ))
        .method_not_allowed_fallback(|| async { HttpError::MethodNotAllowed })
        .fallback(|| async { HttpError::NotFound })
        .layer(middleware::from_fn(trace_request))
}

async fn ready(State(pool): State<PgPool>) -> Result<Json<serde_json::Value>, HttpError> {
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
    Ok(Json(json!({"status": "ready"})))
}

async fn trace_request(mut request: Request, next: Next) -> Response {
    let request_id = Uuid::new_v4();
    let trace_id = Uuid::new_v4();
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map_or("<unmatched>", MatchedPath::as_str);
    let no_store = route == auth::REGISTER_PATH;
    let span = tracing::info_span!(
        "http_request",
        %request_id,
        %trace_id,
        method = %request.method(),
        route,
    );

    async move {
        let started = Instant::now();
        let deadline = started + REQUEST_TIMEOUT;
        request.extensions_mut().insert(RequestDeadline(deadline));
        let mut response = timeout_at(deadline.into(), next.run(request))
            .await
            .unwrap_or_else(|_| HttpError::RequestTimeout.into_response());
        if no_store {
            response
                .headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        }
        response.headers_mut().insert(
            REQUEST_ID_HEADER,
            HeaderValue::from_str(&request_id.to_string())
                .expect("UUIDs contain only header-safe ASCII"),
        );
        let status = response.status();
        tracing::info!(
            status = status.as_u16(),
            duration_ms = started.elapsed().as_millis() as u64,
            operation = "http_request",
            outcome = if status.is_client_error() || status.is_server_error() {
                "failure"
            } else {
                "success"
            },
            error_code = response
                .extensions()
                .get::<HttpError>()
                .map(|error| error.code()),
            "HTTP request completed"
        );
        response
    }
    .instrument(span)
    .await
}
