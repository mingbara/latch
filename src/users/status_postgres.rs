//! PostgreSQL account activity updates and session version revocation.

use std::time::Instant;

use sqlx::{PgConnection, PgPool};

use super::{User, model::SetStatus, policy, postgres::lock_user, service::UserStatusStore};
use crate::{
    permissions,
    roles::{
        ManagementError,
        assignment_postgres::admin_facts,
        management::{self, Mutation},
    },
};

/// Primary database adapter for administrator account status changes.
#[derive(Clone)]
pub(crate) struct PgUserStatus(
    /// The pool used for each transaction attempt.
    pub(crate) PgPool,
);

/// Rechecks authorization under the Admin lock and audits committed changes.
impl UserStatusStore for PgUserStatus {
    /// Update the account and revoke old versions when disabling it.
    async fn set_status(
        &self,
        command: SetStatus,
        deadline: Instant,
    ) -> Result<User, ManagementError> {
        let outcome = management::run(
            &self.0,
            "set_user_status",
            command.actor,
            permissions::USERS_UPDATE,
            deadline,
            &command,
            |connection, command| Box::pin(apply_status(connection, command)),
        )
        .await?;
        if outcome.changed {
            tracing::info!(
                operation = "set_user_status",
                outcome = "committed",
                actor_id = %command.actor,
                target_id = %command.target,
                is_active = command.active,
                "user status changed"
            );
        }
        Ok(outcome.value)
    }
}

/// Lock the user, run the status rules, and apply any necessary change.
async fn apply_status(
    connection: &mut PgConnection,
    command: &SetStatus,
) -> Result<Result<Mutation<User>, ManagementError>, sqlx::Error> {
    let Some(current) = lock_user(connection, command.target).await? else {
        return Ok(Err(ManagementError::NotFound));
    };
    let facts = admin_facts(connection, command.target).await?;
    let changed = match policy::status_changes(command, current.is_active, &facts) {
        Ok(changed) => changed,
        Err(error) => return Ok(Err(error)),
    };
    let value = if changed {
        let (id, email, is_active, created_at, updated_at) = sqlx::query_as(
            "UPDATE users SET is_active = $2,
                              auth_version = auth_version + CASE WHEN $2 THEN 0 ELSE 1 END,
                              updated_at = statement_timestamp()
             WHERE id = $1 RETURNING id, email, is_active, created_at, updated_at",
        )
        .bind(command.target)
        .bind(command.active)
        .fetch_one(connection)
        .await?;
        User {
            id,
            email,
            is_active,
            created_at,
            updated_at,
        }
    } else {
        current
    };
    Ok(Ok(Mutation { value, changed }))
}
