//! HTTP router composition, database startup, and graceful server shutdown.
//!
//! The server checks or initializes its schema before binding the listener. The
//! router uses the same PostgreSQL pool for readiness and application requests.

use std::{
    future::IntoFuture,
    io,
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    extract::{MatchedPath, Request, State},
    http::{HeaderValue, header::CACHE_CONTROL},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{MethodRouter, delete, get, patch, post, put},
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

mod bootstrap;
pub use bootstrap::{BootstrapCommandError, bootstrap_admin};

/// Maximum time to acquire a PostgreSQL connection.
const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(1);
/// Maximum time to wait for the readiness probe query.
const QUERY_TIMEOUT: Duration = Duration::from_secs(3);
/// Total time allotted to processing a routed HTTP request.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// Time allowed for active HTTP requests and connections to drain.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(15);
/// Time allowed for the PostgreSQL pool to close.
const POOL_CLOSE_TIMEOUT: Duration = Duration::from_secs(3);
/// Response header carrying the server-generated request identifier.
const REQUEST_ID_HEADER: &str = "x-request-id";

/// Shared deadline for a handler and any deadline-aware work it starts.
#[derive(Clone, Copy)]
pub(crate) struct RequestDeadline(
    /// Monotonic instant when the request budget expires.
    pub(crate) Instant,
);

/// Startup and server runtime failures with safe diagnostic messages.
#[derive(Debug, Error)]
pub enum ServerError {
    /// Required startup settings are missing or invalid.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// The server could not establish a PostgreSQL connection.
    #[error("database connection failed")]
    DatabaseConnection,
    /// Applying or checking the database schema failed.
    #[error("database schema initialization failed: {0}")]
    DatabaseInitialize(#[source] database::DatabaseError),
    /// The database did not pass the read-only schema checks.
    #[error("database schema verification failed: {0}")]
    DatabaseVerify(#[source] database::DatabaseError),
    /// The listener could not bind or report its local address.
    #[error("HTTP listener failed to bind: {0}")]
    Bind(#[source] io::Error),
    /// The HTTP server returned an I/O error.
    #[error("HTTP server failed: {0}")]
    Serve(#[source] io::Error),
    /// A shutdown signal listener could not be installed or reported an error.
    #[error("shutdown signal listener failed: {0}")]
    Signal(#[source] io::Error),
    /// Active HTTP connections outlasted the drain deadline.
    #[error("HTTP server shutdown exceeded its deadline")]
    DrainTimeout,
    /// The database pool outlasted its shutdown deadline.
    #[error("database pool did not close before the shutdown deadline")]
    PoolCloseTimeout,
}

/// Apply business and session migrations using the deployment credentials.
///
/// Reads only the database configuration from `DATABASE_URL` and runs without an
/// HTTP listener. Schema initialization requires migration privileges.
///
/// # Errors
///
/// Returns [`ServerError::Config`] for invalid database settings,
/// [`ServerError::DatabaseConnection`] if the pool cannot connect, or
/// [`ServerError::DatabaseInitialize`] if migrations or schema checks fail.
/// After successful initialization, returns [`ServerError::PoolCloseTimeout`]
/// if the pool cannot close in time.
pub async fn migrate() -> Result<(), ServerError> {
    let pool = connect(database_from_env()?).await?;
    let migration = database::initialize(&pool)
        .await
        .map_err(ServerError::DatabaseInitialize);
    let close = close_pool(&pool).await;
    migration.and(close)
}

/// Start serving HTTP after the configured database passes its startup checks.
///
/// Development startup applies migrations, while production startup verifies
/// the schema with read-only queries. On shutdown, the server stops accepting
/// new connections, drains active work within a deadline, and closes the pool.
///
/// # Errors
///
/// Returns [`ServerError::DatabaseConnection`] if the pool cannot connect,
/// [`ServerError::DatabaseInitialize`] or [`ServerError::DatabaseVerify`] if
/// startup checks fail, and [`ServerError::Bind`] if the listener cannot start.
/// Serving or shutdown can return [`ServerError::Serve`], [`ServerError::Signal`],
/// [`ServerError::DrainTimeout`], or [`ServerError::PoolCloseTimeout`].
pub async fn serve(config: Config) -> Result<(), ServerError> {
    let secure = config.cookie_secure();
    let options = config
        .database
        .options([("statement_timeout", "3s"), ("lock_timeout", "1s")]);
    let pool = connect(options).await?;
    let sessions = auth::Sessions::new(pool.clone(), secure);
    let limits = auth::AuthLimits::new();
    let http = build_router(
        pool.clone(),
        &config.origin,
        config.hash_concurrency,
        sessions.clone(),
        limits.clone(),
    );
    let result = tokio::select! {
        result=serve_with_pool(config.bind_addr, config.environment, &pool, http)=>result,
        never=maintain_sessions(sessions,limits)=>match never {},
    };
    let close = close_pool(&pool).await;
    result.and(close)
}

/// Open a pool with bounded acquisition and SQL statement logging disabled.
async fn connect(options: PgConnectOptions) -> Result<PgPool, ServerError> {
    PgPoolOptions::new()
        .acquire_timeout(ACQUIRE_TIMEOUT)
        .connect_with(options.disable_statement_logging())
        .await
        .map_err(|_| ServerError::DatabaseConnection)
}

/// Close the pool within the shutdown deadline.
async fn close_pool(pool: &PgPool) -> Result<(), ServerError> {
    timeout(POOL_CLOSE_TIMEOUT, pool.close())
        .await
        .map_err(|_| ServerError::PoolCloseTimeout)
}

/// Prepare the schema and serve HTTP until a shutdown signal or I/O failure.
///
/// The caller owns the pool and closes it after this routine returns.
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
    let server = axum::serve(
        listener,
        http.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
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

/// Build the HTTP router with a shared PostgreSQL pool and default hash concurrency.
///
/// Supply the canonical origin for mutations. This helper always issues Secure cookies.
/// The server uses the transport policy from its validated configuration.
/// The caller provides a pool whose schema is ready before accepting traffic.
///
/// # Examples
///
/// The router can be constructed with a lazy pool without opening a connection.
///
/// ```
/// use latch::app;
/// use sqlx::postgres::PgPoolOptions;
///
/// # #[tokio::main]
/// # async fn main() -> Result<(), sqlx::Error> {
/// let pool = PgPoolOptions::new().connect_lazy("postgres://localhost/latch")?;
/// let router = app::router(pool, "http://localhost:3000");
/// # drop(router);
/// # Ok(())
/// # }
/// ```
pub fn router(pool: PgPool, origin: &str) -> Router {
    build_router(
        pool.clone(),
        origin,
        DEFAULT_HASH_CONCURRENCY,
        auth::Sessions::new(pool, true),
        auth::AuthLimits::new(),
    )
}

/// Periodically prune inactive rate counters and a bounded batch of expired sessions.
async fn maintain_sessions(
    sessions: auth::Sessions,
    limits: auth::AuthLimits,
) -> std::convert::Infallible {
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

/// Inject account, authorization and session adapters into the HTTP routes.
fn build_router(
    pool: PgPool,
    origin: &str,
    hash_concurrency: usize,
    sessions: auth::Sessions,
    limits: auth::AuthLimits,
) -> Router {
    use crate::{extractors, permissions, roles, users};
    let accounts = auth::PgRegistration(pool.clone());
    let grants = permissions::PgPermissions::new(pool.clone());
    let user_directory = Router::new()
        .route("/users", get(users::list::<users::PgUsers>))
        .route("/users/{id}", get(users::detail::<users::PgUsers>))
        .with_state(users::PgUsers(pool.clone()))
        .route_layer(middleware::from_fn_with_state(
            extractors::RequirePermission(permissions::USERS_READ),
            extractors::authorize::<permissions::PgPermissions>,
        ));
    let role_directory = Router::new()
        .route("/roles", get(roles::list::<roles::PgRoles>))
        .route("/roles/{id}", get(roles::detail::<roles::PgRoles>))
        .with_state(roles::PgRoles(pool.clone()))
        .route_layer(middleware::from_fn_with_state(
            extractors::RequirePermission(permissions::ROLES_READ),
            extractors::authorize::<permissions::PgPermissions>,
        ));
    let permission_catalog = Router::new()
        .route(
            "/permissions",
            get(permissions::list::<permissions::PgPermissions>),
        )
        .with_state(grants.clone())
        .route_layer(middleware::from_fn_with_state(
            extractors::RequirePermission(permissions::PERMISSIONS_READ),
            extractors::authorize::<permissions::PgPermissions>,
        ));
    let management = Router::new()
        .route(
            "/users/{id}",
            require_management_permission(
                patch(users::update_status::<users::PgUserStatus>),
                permissions::USERS_UPDATE,
            ),
        )
        .with_state(users::PgUserStatus(pool.clone()))
        .route(
            "/users/{id}/roles",
            require_management_permission(
                put(users::replace_roles::<roles::PgUserRoles>),
                permissions::USERS_ASSIGN_ROLES,
            ),
        )
        .with_state(roles::PgUserRoles(pool.clone()))
        .route(
            "/roles",
            require_management_permission(
                post(roles::create::<roles::PgRoleManagement>),
                permissions::ROLES_CREATE,
            ),
        )
        .route(
            "/roles/{id}",
            require_management_permission(
                patch(roles::update::<roles::PgRoleManagement>),
                permissions::ROLES_UPDATE,
            )
            .merge(require_management_permission(
                delete(roles::delete::<roles::PgRoleManagement>),
                permissions::ROLES_DELETE,
            )),
        )
        .route(
            "/roles/{id}/permissions",
            require_management_permission(
                put(roles::replace_permissions::<roles::PgRoleManagement>),
                permissions::ROLES_UPDATE,
            ),
        )
        .with_state(roles::PgRoleManagement(pool.clone()))
        .route_layer(middleware::from_fn_with_state(
            Arc::<str>::from(origin),
            crate::request::check_management_headers,
        ));

    Router::new()
        .route("/ready", get(ready))
        .with_state(pool)
        .merge(user_directory)
        .merge(role_directory)
        .merge(permission_catalog)
        .merge(management)
        .layer(axum::Extension(grants))
        .merge(auth::router(
            accounts.clone(),
            auth::PasswordHasher::new(hash_concurrency),
            origin,
            sessions.clone(),
            limits,
        ))
        .layer(axum::Extension(accounts))
        .layer(axum::Extension(sessions))
        .method_not_allowed_fallback(|| async { HttpError::MethodNotAllowed })
        .fallback(|| async { HttpError::NotFound })
        .layer(middleware::from_fn(trace_request))
}

/// Reject unauthenticated or unprivileged requests before extracting write inputs.
fn require_management_permission<S>(
    method: MethodRouter<S>,
    permission: &'static str,
) -> MethodRouter<S>
where
    S: Clone + Send + Sync + 'static,
{
    use crate::{extractors, permissions};
    method.layer(middleware::from_fn_with_state(
        extractors::RequirePermission(permission),
        extractors::authorize::<permissions::PgPermissions>,
    ))
}

/// Probe PostgreSQL within separate connection and query deadlines.
///
/// Reports a sanitized service-unavailable response if either step fails.
/// Schema compatibility is checked separately at startup.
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

/// Assign fresh request and trace identifiers and enforce the request deadline.
///
/// Logs matched route templates and sanitized error codes. Returns the request
/// identifier on every response and prevents caching personal responses.
async fn trace_request(mut request: Request, next: Next) -> Response {
    let request_id = Uuid::new_v4();
    let trace_id = Uuid::new_v4();
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map_or("<unmatched>", MatchedPath::as_str);
    let no_store = route.starts_with("/auth/")
        || matches!(
            route,
            "/users"
                | "/users/{id}"
                | "/users/{id}/roles"
                | "/roles"
                | "/roles/{id}"
                | "/roles/{id}/permissions"
                | "/permissions"
        );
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
