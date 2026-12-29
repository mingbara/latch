//! HTTP application composition and deployment entry points.
//!
//! The server checks or initializes its schema before binding the listener. The
//! router uses the same PostgreSQL pool for readiness and application requests.

use crate::{auth, config::Config};

mod bootstrap;
mod database;
mod health;
mod maintenance;
mod middleware;
mod openapi;
mod router;
mod server;
mod swagger;

pub use bootstrap::{BootstrapCommandError, bootstrap_admin};
pub use database::migrate;
pub use openapi::document as openapi_document;
pub use router::router;
pub use server::ServerError;

/// Serialize the OpenAPI contract as canonical pretty-printed JSON with a final newline.
///
/// Serialization uses sorted object keys for reproducible output.
///
/// # Errors
///
/// Returns a serialization error if the generated document cannot be represented as JSON.
pub fn openapi_json() -> Result<String, serde_json::Error> {
    let mut sorted = serde_json::to_value(openapi_document())?;
    sorted.sort_all_objects();
    let mut json = serde_json::to_string_pretty(&sorted)?;
    json.push('\n');
    Ok(json)
}

/// Start serving HTTP after the configured database passes its startup checks.
///
/// Development startup applies migrations, while production startup verifies
/// the schema with read-only queries. The API reference is available in
/// development. On shutdown, the server stops accepting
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
    let pool = database::connect(options).await?;
    let sessions = auth::Sessions::new(pool.clone(), secure);
    let limits = auth::AuthLimits::new(config.trusted_proxy_ips);
    let http = router::build_router(
        pool.clone(),
        &config.origin,
        config.hash_concurrency,
        sessions.clone(),
        limits.clone(),
        config.environment,
    );
    let result = tokio::select! {
        result = server::serve_with_pool(config.bind_addr, config.environment, &pool, http) => result,
        never = maintenance::maintain_sessions(sessions, limits) => match never {},
    };
    let close = database::close_pool(&pool).await;
    result.and(close)
}
