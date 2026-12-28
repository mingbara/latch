//! Schema checks, listener startup, and bounded HTTP shutdown.

use std::{future::IntoFuture, io, net::SocketAddr, time::Duration};

use axum::Router;
use sqlx::PgPool;
use thiserror::Error;
use tokio::{net::TcpListener, signal, sync::oneshot, time::timeout};

use crate::{
    config::{ConfigError, Environment},
    database,
};

/// Time allowed for active HTTP requests and connections to drain.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(15);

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

/// Prepare the schema and serve HTTP until a shutdown signal or I/O failure.
///
/// The caller owns the pool and closes it after this routine returns.
pub(super) async fn serve_with_pool(
    bind_addr: SocketAddr,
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
        http.into_make_service_with_connect_info::<SocketAddr>(),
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
