//! PostgreSQL pool lifecycle and the deployment migration entry point.

use std::time::Duration;

use sqlx::{
    ConnectOptions, PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use tokio::time::timeout;

use crate::{config::database_from_env, database};

use super::server::ServerError;

/// Maximum time to acquire a PostgreSQL connection.
pub(super) const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(1);

/// Time allowed for the PostgreSQL pool to close.
const POOL_CLOSE_TIMEOUT: Duration = Duration::from_secs(3);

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

/// Open a pool with bounded acquisition and SQL statement logging disabled.
pub(super) async fn connect(options: PgConnectOptions) -> Result<PgPool, ServerError> {
    PgPoolOptions::new()
        .acquire_timeout(ACQUIRE_TIMEOUT)
        .connect_with(options.disable_statement_logging())
        .await
        .map_err(|_| ServerError::DatabaseConnection)
}

/// Close the pool within the shutdown deadline.
pub(super) async fn close_pool(pool: &PgPool) -> Result<(), ServerError> {
    timeout(POOL_CLOSE_TIMEOUT, pool.close())
        .await
        .map_err(|_| ServerError::PoolCloseTimeout)
}
