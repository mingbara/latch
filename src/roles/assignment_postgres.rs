//! PostgreSQL role assignment changes and administrator membership projections.

use std::{collections::BTreeSet, time::Instant};

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::{
    ADMIN_ROLE_ID, AdminFacts, ManagementDecision, ManagementError, ManagementOperation,
    assignment,
    assignment_service::UserRoleStore,
    management,
    model::{AssignmentDifference, ReplaceUserRoles},
};
use crate::users;

/// Primary database adapter for administrator role replacement.
#[derive(Clone)]
pub(crate) struct PgUserRoles(
    /// The pool used for each transaction attempt.
    pub(crate) PgPool,
);

/// Validates all role IDs and audits only committed changes.
impl UserRoleStore for PgUserRoles {
    /// Recheck authorization and apply the normalized replacement in one transaction.
    async fn replace_roles(
        &self,
        command: ReplaceUserRoles,
        deadline: Instant,
    ) -> Result<(), ManagementError> {
        let actor = command.actor;
        let target = command.target;
        let operation = ManagementOperation::ReplaceUserRoles;
        let outcome = management::run(
            &self.0,
            operation,
            actor,
            deadline,
            &command,
            |connection, command| Box::pin(apply_roles(connection, command)),
        )
        .await?;
        if outcome.changed {
            let AssignmentDifference { added, removed } = outcome.value;
            tracing::info!(
                operation = operation.name(),
                outcome = "committed",
                actor_id = %actor,
                target_id = %target,
                added_role_ids = ?added,
                removed_role_ids = ?removed,
                "user role assignments changed"
            );
        }
        Ok(())
    }
}

/// Read administrator membership facts after the Admin and target locks are held.
pub(crate) async fn admin_facts(
    connection: &mut PgConnection,
    target: Uuid,
) -> Result<AdminFacts, sqlx::Error> {
    let (target_admin, other_active_admin) = sqlx::query_as(
        "SELECT EXISTS (SELECT FROM user_roles WHERE user_id = $1 AND role_id = $2),
                EXISTS (
                    SELECT FROM user_roles ur JOIN users u ON u.id = ur.user_id
                    WHERE ur.role_id = $2 AND ur.user_id <> $1 AND u.is_active
                )",
    )
    .bind(target)
    .bind(ADMIN_ROLE_ID)
    .fetch_one(connection)
    .await?;
    Ok(AdminFacts {
        target_admin,
        other_active_admin,
    })
}

/// Lock the target and apply the complete, validated role replacement.
async fn apply_roles(
    connection: &mut PgConnection,
    command: &ReplaceUserRoles,
) -> Result<ManagementDecision<AssignmentDifference>, sqlx::Error> {
    let target = command.target;
    let desired = command.desired();
    let Some(target_active) = users::lock_activity(connection, target).await? else {
        return Ok(ManagementDecision::Rejected(ManagementError::NotFound));
    };
    let desired_ids: Vec<_> = desired.iter().copied().collect();
    let all_exist: bool = sqlx::query_scalar(
        "SELECT count(*) = cardinality($1::uuid[]) FROM roles WHERE id = ANY($1)",
    )
    .bind(&desired_ids)
    .fetch_one(&mut *connection)
    .await?;
    if !all_exist {
        return Ok(ManagementDecision::Rejected(ManagementError::Invalid));
    }

    let previous: BTreeSet<_> =
        sqlx::query_scalar("SELECT role_id FROM user_roles WHERE user_id = $1")
            .bind(target)
            .fetch_all(&mut *connection)
            .await?
            .into_iter()
            .collect();
    let facts = admin_facts(connection, target).await?;
    match assignment::assignment_changes(
        command.actor,
        target,
        &previous,
        desired,
        target_active,
        &facts,
    ) {
        Ok(false) => {
            return Ok(ManagementDecision::Unchanged(
                AssignmentDifference::default(),
            ));
        }
        Err(error) => return Ok(ManagementDecision::Rejected(error)),
        Ok(true) => {}
    }

    let added: Vec<_> = desired.difference(&previous).copied().collect();
    let removed: Vec<_> = previous.difference(desired).copied().collect();
    apply_difference(connection, target, &added, &removed).await?;
    Ok(ManagementDecision::Changed(AssignmentDifference {
        added,
        removed,
    }))
}

/// Apply only the changed assignments and detect silently skipped row writes.
async fn apply_difference(
    connection: &mut PgConnection,
    target: Uuid,
    added: &[Uuid],
    removed: &[Uuid],
) -> Result<(), sqlx::Error> {
    if !removed.is_empty() {
        let deleted =
            sqlx::query("DELETE FROM user_roles WHERE user_id = $1 AND role_id = ANY($2)")
                .bind(target)
                .bind(removed)
                .execute(&mut *connection)
                .await?;
        if deleted.rows_affected() != removed.len() as u64 {
            return Err(sqlx::Error::RowNotFound);
        }
    }
    if !added.is_empty() {
        let inserted =
            sqlx::query("INSERT INTO user_roles (user_id, role_id) SELECT $1, unnest($2::uuid[])")
                .bind(target)
                .bind(added)
                .execute(connection)
                .await?;
        if inserted.rows_affected() != added.len() as u64 {
            return Err(sqlx::Error::RowNotFound);
        }
    }
    Ok(())
}
