//! Composition for the standalone administrator initialization command.

use std::time::{Duration, Instant};

use thiserror::Error;
use tracing::Instrument;
use uuid::Uuid;

use crate::{
    config::{ConfigError, database_from_env},
    roles::{self, BootstrapError, BootstrapOutcome, PgBootstrap},
};

use super::database::{close_pool, connect};

/// Time allowed for the promotion and any transaction retries.
const BOOTSTRAP_TIMEOUT: Duration = Duration::from_secs(10);

/// Safe diagnostics for administrator initialization.
#[derive(Debug, Error)]
pub enum BootstrapCommandError {
    /// Required database configuration is missing or invalid.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// A bounded database connection attempt failed.
    #[error("database connection failed")]
    Connection,
    /// The initialization transaction was rejected or could not be confirmed.
    #[error(transparent)]
    Promotion(#[from] BootstrapError),
}

/// Assigns the built-in Admin role to an eligible active account.
///
/// Reads `DATABASE_URL` and uses the existing schema. The command holds no HTTP
/// listener and needs only the database privileges for the initialization transaction.
///
/// # Errors
///
/// Returns configuration or connection errors before the transaction begins,
/// or a promotion error when eligibility or persistence cannot be confirmed.
pub async fn bootstrap_admin(user_id: Uuid) -> Result<BootstrapOutcome, BootstrapCommandError> {
    let span =
        tracing::info_span!("bootstrap_admin", run_id=%Uuid::new_v4(), trace_id=%Uuid::new_v4());
    async {
        let pool = connect(database_from_env()?.options([
            ("statement_timeout", "3s"),
            ("lock_timeout", "1s"),
        ]))
        .await
        .map_err(|_| BootstrapCommandError::Connection)?;
        let store = PgBootstrap(pool);
        let outcome =
            roles::bootstrap_admin(&store, user_id, Instant::now() + BOOTSTRAP_TIMEOUT).await;

        match &outcome {
            Ok(BootstrapOutcome::Promoted) => tracing::info!(
                operation = "bootstrap_admin",
                actor = "local_operator",
                outcome = "promoted",
                target_id = %user_id,
                "assigned the built-in Admin role"
            ),
            Ok(BootstrapOutcome::AlreadyAdmin) => {}
            Err(error) => tracing::warn!(
                operation = "bootstrap_admin",
                actor = "local_operator",
                outcome = if *error == BootstrapError::OutcomeUnknown { "outcome_unknown" } else { "failure" },
                error_code = error.code(),
                target_id = %user_id,
                "administrator initialization did not complete"
            ),
        }
        if close_pool(&store.0).await.is_err() {
            tracing::warn!(operation = "bootstrap_admin", "database pool close timed out");
        }
        outcome.map_err(BootstrapCommandError::from)
    }
    .instrument(span)
    .await
}
