//! PostgreSQL writes owned by the roles module.

use sqlx::{PgConnection, PgPool};
use tokio::time::{Instant, timeout_at};
use uuid::Uuid;

use crate::{
    database::write::{AttemptError, WriteError, commit_write, retry_write, rollback_write},
    users,
};

use super::{
    ADMIN_ROLE_ID, BootstrapError, BootstrapOutcome, USER_ROLE_ID, model::BootstrapState, policy,
    service::BootstrapStore,
};

/// Assigns the built-in User role through the caller’s connection.
///
/// The caller controls the transaction and can roll back the account if the assignment fails.
///
/// # Errors
///
/// Propagates database write failures and returns an error if no role assignment is written.
pub(crate) async fn assign_default_role(
    connection: &mut PgConnection,
    user_id: Uuid,
) -> Result<(), sqlx::Error> {
    assign_role(connection, user_id, USER_ROLE_ID).await
}

/// Adds exactly one assignment through the caller's transaction.
async fn assign_role(
    connection: &mut PgConnection,
    user_id: Uuid,
    role_id: Uuid,
) -> Result<(), sqlx::Error> {
    let inserted = sqlx::query("INSERT INTO user_roles (user_id, role_id) VALUES ($1, $2)")
        .bind(user_id)
        .bind(role_id)
        .execute(connection)
        .await?;
    if inserted.rows_affected() != 1 {
        return Err(sqlx::Error::RowNotFound);
    }
    Ok(())
}

/// Persists administrator initialization in PostgreSQL.
pub(crate) struct PgBootstrap(
    /// The pool from which each attempt obtains a transaction.
    pub(crate) PgPool,
);

/// Runs initialization using bounded retries of confirmed aborts.
impl BootstrapStore for PgBootstrap {
    /// Repeats the entire transaction, including eligibility checks, on retry.
    async fn promote(
        &self,
        user_id: Uuid,
        deadline: std::time::Instant,
    ) -> Result<BootstrapOutcome, BootstrapError> {
        let deadline = Instant::from_std(deadline);
        retry_write("bootstrap_admin", deadline, || {
            self.promote_once(user_id, deadline)
        })
        .await
        .map_err(|error| match error {
            WriteError::Unavailable => BootstrapError::Unavailable,
            WriteError::OutcomeUnknown => BootstrapError::OutcomeUnknown,
        })?
    }
}

/// Implements the transaction and its locked projections.
impl PgBootstrap {
    /// Locks Admin before reading eligibility and commits only a new assignment.
    async fn promote_once(
        &self,
        user_id: Uuid,
        deadline: Instant,
    ) -> Result<Result<BootstrapOutcome, BootstrapError>, AttemptError> {
        let unavailable = || AttemptError::Rejected(WriteError::Unavailable);
        // The eligibility read must take a fresh snapshot after acquiring the lock.
        let mut tx = timeout_at(
            deadline,
            self.0.begin_with("BEGIN ISOLATION LEVEL READ COMMITTED"),
        )
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())?;
        let write = timeout_at(deadline, async {
            let state = bootstrap_state(&mut tx, user_id).await?;
            let outcome = policy::bootstrap(state);
            if matches!(outcome, Ok(BootstrapOutcome::Promoted)) {
                assign_role(&mut tx, user_id, ADMIN_ROLE_ID).await?;
            }
            Ok::<_, sqlx::Error>(outcome)
        })
        .await
        .map_err(|_| unavailable())?;

        match write {
            Ok(Ok(BootstrapOutcome::Promoted)) => {
                commit_write(tx, deadline).await?;
                Ok(Ok(BootstrapOutcome::Promoted))
            }
            Ok(outcome) => {
                timeout_at(deadline, tx.rollback())
                    .await
                    .map_err(|_| unavailable())?
                    .map_err(|_| unavailable())?;
                Ok(outcome)
            }
            Err(error) => Err(rollback_write(tx, &error, deadline).await),
        }
    }
}

/// Locks the built-in Admin row and projects the latest eligibility facts.
async fn bootstrap_state(
    connection: &mut PgConnection,
    user_id: Uuid,
) -> Result<BootstrapState, sqlx::Error> {
    lock_admin(connection).await?;

    let target_active = users::lock_activity(connection, user_id).await?;
    let super::AdminFacts {
        target_admin,
        other_active_admin,
    } = super::assignment_postgres::admin_facts(connection, user_id).await?;
    Ok(BootstrapState {
        target_active,
        target_admin,
        other_active_admin,
    })
}

/// Acquire the fixed Admin row lock through the caller's transaction.
///
/// # Errors
///
/// Propagates database failures and fails closed if the seeded Admin row is absent.
pub(super) async fn lock_admin(connection: &mut PgConnection) -> Result<(), sqlx::Error> {
    sqlx::query_scalar::<_, Uuid>("SELECT id FROM roles WHERE id = $1 FOR UPDATE")
        .bind(ADMIN_ROLE_ID)
        .fetch_one(connection)
        .await?;
    Ok(())
}
