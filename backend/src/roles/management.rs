//! Shared locking, authorization, and retries for management transactions.

use std::{future::Future, pin::Pin, time::Instant};

use sqlx::{PgConnection, PgPool};
use tokio::time::timeout_at;
use uuid::Uuid;

use crate::database::write::{
    WriteError, acquire_write, begin_write, cancel_write, commit_write, retry_write,
    rollback_write, statement_timeout,
};

use super::{
    ADMIN_ROLE_ID, ManagementDecision, ManagementError, ManagementOperation, Mutation,
    postgres::lock_admin,
};

/// The SQL and policy result returned by a management write within a transaction.
pub(crate) type ManagementFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<ManagementDecision<T>, sqlx::Error>> + Send + 'a>>;

/// Lock the built-in Admin role and check that the actor retains the required grant.
///
/// The connection must be in a READ COMMITTED transaction. The fresh
/// READ COMMITTED snapshot after the row lock includes earlier management writes.
///
/// # Errors
///
/// Propagates database failures when locking or authorizing.
async fn lock_and_authorize(
    tx: &mut PgConnection,
    actor: Uuid,
    permission: &'static str,
) -> Result<bool, sqlx::Error> {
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
    .fetch_one(tx)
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
    operation: ManagementOperation,
    actor: Uuid,
    deadline: Instant,
    command: &C,
    apply: impl for<'a> Fn(&'a mut PgConnection, &'a C) -> ManagementFuture<'a, T>,
) -> Result<Mutation<T>, ManagementError> {
    let deadline = deadline.into();
    retry_write(operation.name(), deadline, || async {
        let mut connection = acquire_write(pool, deadline).await?;
        let mut tx = begin_write(
            &mut connection,
            deadline,
            "BEGIN ISOLATION LEVEL READ COMMITTED",
        )
        .await?;
        let result = timeout_at(deadline, async {
            if !lock_and_authorize(&mut tx, actor, operation.permission()).await? {
                return Ok(ManagementDecision::Rejected(ManagementError::Forbidden));
            }
            apply(&mut tx, command).await
        })
        .await
        .map_err(statement_timeout)?;
        match result {
            Ok(ManagementDecision::Changed(value)) => {
                commit_write(tx, deadline).await?;
                Ok(Ok(Mutation {
                    value,
                    changed: true,
                }))
            }
            Ok(ManagementDecision::Unchanged(value)) => {
                cancel_write(tx, deadline).await?;
                Ok(Ok(Mutation {
                    value,
                    changed: false,
                }))
            }
            Ok(ManagementDecision::Rejected(error)) => {
                cancel_write(tx, deadline).await?;
                Ok(Err(error))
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
