//! Shared locking, authorization, and retries for management transactions.

use std::{future::Future, pin::Pin, time::Instant};

use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use tokio::time::timeout_at;
use uuid::Uuid;

use crate::database::write::{AttemptError, WriteError, commit_write, retry_write, rollback_write};

pub(crate) use super::model::Mutation;
use super::{ADMIN_ROLE_ID, ManagementError, postgres::lock_admin};

/// The SQL and policy result returned by a management write within a transaction.
pub(crate) type ManagementFuture<'a, T> = Pin<
    Box<dyn Future<Output = Result<Result<Mutation<T>, ManagementError>, sqlx::Error>> + Send + 'a>,
>;

/// Lock the built-in Admin role and check that the actor retains the required grant.
///
/// The transaction must not have read or locked any data yet. The fresh
/// READ COMMITTED snapshot after the row lock includes earlier management writes.
///
/// # Errors
///
/// Propagates database failures when establishing isolation, locking, or authorizing.
pub(crate) async fn lock_and_authorize(
    tx: &mut Transaction<'_, Postgres>,
    actor: Uuid,
    permission: &'static str,
) -> Result<bool, sqlx::Error> {
    sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
        .execute(&mut **tx)
        .await?;
    lock_admin(tx).await?;
    let allowed = sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT FROM users u
            JOIN user_roles ur ON ur.user_id = u.id
            JOIN role_permissions rp ON rp.role_id = ur.role_id
            JOIN permissions p ON p.id = rp.permission_id
            WHERE u.id = $1 AND u.is_active AND ur.role_id = $2 AND p.name = $3
        )",
    )
    .bind(actor)
    .bind(ADMIN_ROLE_ID)
    .bind(permission)
    .fetch_one(&mut **tx)
    .await?;
    tracing::info!(
        operation = "authorize_management",
        actor_id = %actor,
        permission,
        outcome = if allowed { "allowed" } else { "denied" },
        "checked administrator authority under lock"
    );
    Ok(allowed)
}

/// Run an authorized mutation with a shared deadline and bounded rollback retries.
///
/// Each attempt starts a new transaction and repeats authorization before running
/// the adapter's writes. Domain rejections and no-ops roll back. A changed result
/// is returned only after PostgreSQL confirms the commit.
///
/// # Errors
///
/// Returns the policy failure or a safe persistence failure, including an
/// unconfirmed commit which is never automatically retried.
pub(crate) async fn run<C: Sync, T>(
    pool: &PgPool,
    operation: &'static str,
    actor: Uuid,
    permission: &'static str,
    deadline: Instant,
    command: &C,
    apply: impl for<'a> Fn(&'a mut PgConnection, &'a C) -> ManagementFuture<'a, T>,
) -> Result<Mutation<T>, ManagementError> {
    let deadline = deadline.into();
    retry_write(operation, deadline, || async {
        let unavailable = || AttemptError::Rejected(WriteError::Unavailable);
        let mut tx = timeout_at(deadline, pool.begin())
            .await
            .map_err(|_| unavailable())?
            .map_err(|_| unavailable())?;
        let result = timeout_at(deadline, async {
            if !lock_and_authorize(&mut tx, actor, permission).await? {
                return Ok(Err(ManagementError::Forbidden));
            }
            apply(&mut tx, command).await
        })
        .await
        .map_err(|_| unavailable())?;
        match result {
            Ok(Ok(mutation)) if mutation.changed => {
                commit_write(tx, deadline).await?;
                Ok(Ok(mutation))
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
    })
    .await
    .map_err(|error| match error {
        WriteError::Unavailable => ManagementError::Unavailable,
        WriteError::OutcomeUnknown => ManagementError::OutcomeUnknown,
    })?
}
