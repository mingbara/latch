//! PostgreSQL adapter for role metadata and permission assignments.

use std::time::Instant;

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::{
    ManagementDecision, ManagementError, ManagementOperation, management,
    model::{NewRole, Role, RoleChange, RolePatch, RoleWrite, RoleWriteResult},
    policy,
    service::RoleManagement,
};

/// PostgreSQL adapter for atomic role management.
#[derive(Clone)]
pub(crate) struct PgRoleManagement(
    /// The primary pool used for all management transactions.
    pub(crate) PgPool,
);

/// Commits authorized role commands and audits changes after commit.
impl RoleManagement for PgRoleManagement {
    /// Run the appropriate mutation under the shared management lock.
    async fn write(
        &self,
        actor: Uuid,
        command: RoleWrite,
        deadline: Instant,
    ) -> Result<Option<Role>, ManagementError> {
        let (operation, target) = match &command {
            RoleWrite::Create(role) => (ManagementOperation::CreateRole, role.id),
            RoleWrite::Update(role) => (ManagementOperation::UpdateRole, role.id),
            RoleWrite::Delete(id) => (ManagementOperation::DeleteRole, *id),
            RoleWrite::ReplacePermissions { id, .. } => {
                (ManagementOperation::ReplaceRolePermissions, *id)
            }
        };
        let result = management::run(
            &self.0,
            operation,
            actor,
            deadline,
            &command,
            |connection, command| Box::pin(apply(connection, command)),
        )
        .await?;
        if let Some(change) = result.value.change {
            let span = tracing::info_span!("role_management_commit", operation = operation.name(), actor_id = %actor, target_id = %target);
            let _guard = span.enter();
            match change {
                RoleChange::Created | RoleChange::Deleted => tracing::info!(
                    operation = operation.name(),
                    outcome = "committed",
                    "role management change committed"
                ),
                RoleChange::Metadata {
                    name_changed,
                    description_changed,
                } => tracing::info!(
                    operation = operation.name(),
                    outcome = "committed",
                    name_changed,
                    description_changed,
                    "role metadata updated"
                ),
                RoleChange::Permissions { added, removed } => tracing::info!(
                    operation = operation.name(),
                    outcome = "committed",
                    ?added,
                    ?removed,
                    "role permissions replaced"
                ),
            }
        }
        Ok(result.value.role)
    }
}

/// The role row shared by custom-role write projections.
type RoleRow = (Uuid, String, Option<String>);

/// The physical result of a role mutation or its domain rejection.
type WriteResult = Result<ManagementDecision<RoleWriteResult>, sqlx::Error>;

/// Apply a validated command on the transaction after authorization.
async fn apply(connection: &mut PgConnection, command: &RoleWrite) -> WriteResult {
    let id = match command {
        RoleWrite::Create(role) => return create(connection, role).await,
        RoleWrite::Update(role) => role.id,
        RoleWrite::Delete(id) | RoleWrite::ReplacePermissions { id, .. } => *id,
    };
    if let Err(error) = policy::ensure_custom_role(id) {
        return Ok(ManagementDecision::Rejected(error));
    }
    let Some(current) = sqlx::query_as::<_, RoleRow>(
        "SELECT id, name, description FROM roles WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *connection)
    .await?
    else {
        return Ok(ManagementDecision::Rejected(ManagementError::NotFound));
    };

    match command {
        RoleWrite::Create(role) => create(connection, role).await,
        RoleWrite::Update(patch) => update(connection, patch, current).await,
        RoleWrite::Delete(id) => delete(connection, *id).await,
        RoleWrite::ReplacePermissions { id, permission_ids } => {
            replace_permissions(connection, *id, permission_ids).await
        }
    }
}

/// Insert one custom role and classify a case-insensitive name conflict.
async fn create(connection: &mut PgConnection, role: &NewRole) -> WriteResult {
    let row = sqlx::query_as(
        "INSERT INTO roles (id, name, description) VALUES ($1, $2, $3)
         RETURNING id, name, description",
    )
    .bind(role.id)
    .bind(&role.name)
    .bind(&role.description)
    .fetch_one(connection)
    .await;
    role_result(row, RoleChange::Created)
}

/// Update locked metadata, preserving omitted fields and avoiding no-op writes.
async fn update(connection: &mut PgConnection, patch: &RolePatch, current: RoleRow) -> WriteResult {
    let name = patch.name.as_deref().unwrap_or(&current.1);
    let description = patch.description.as_ref().unwrap_or(&current.2);
    let name_changed = name != current.1;
    let description_changed = description != &current.2;
    if !name_changed && !description_changed {
        return Ok(ManagementDecision::Unchanged(RoleWriteResult {
            role: Some(public_role(current)),
            change: None,
        }));
    }
    let row = sqlx::query_as(
        "UPDATE roles SET name = $2, description = $3, updated_at = statement_timestamp()
         WHERE id = $1 RETURNING id, name, description",
    )
    .bind(patch.id)
    .bind(name)
    .bind(description)
    .fetch_one(connection)
    .await;
    role_result(
        row,
        RoleChange::Metadata {
            name_changed,
            description_changed,
        },
    )
}

/// Delete the locked custom role and classify a still-assigned role conflict.
async fn delete(connection: &mut PgConnection, id: Uuid) -> WriteResult {
    let result = sqlx::query("DELETE FROM roles WHERE id = $1")
        .bind(id)
        .execute(connection)
        .await;
    match result {
        Ok(result) if result.rows_affected() == 1 => written(None, RoleChange::Deleted),
        Ok(_) => Err(sqlx::Error::RowNotFound),
        Err(error) if constraint(&error, "user_roles_role_id_fkey") => {
            Ok(ManagementDecision::Rejected(ManagementError::Conflict))
        }
        Err(error) => Err(error),
    }
}

/// Validate the complete grant set, then replace it while holding the target role lock.
async fn replace_permissions(connection: &mut PgConnection, id: Uuid, ids: &[Uuid]) -> WriteResult {
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM permissions WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(&mut *connection)
        .await?;
    if names.len() != ids.len() {
        return Ok(ManagementDecision::Rejected(ManagementError::Invalid));
    }
    if let Err(error) = policy::ensure_delegable(&names) {
        return Ok(ManagementDecision::Rejected(error));
    }

    let current: Vec<Uuid> = sqlx::query_scalar(
        "SELECT permission_id FROM role_permissions WHERE role_id = $1 ORDER BY permission_id",
    )
    .bind(id)
    .fetch_all(&mut *connection)
    .await?;
    if current == ids {
        return Ok(ManagementDecision::Unchanged(RoleWriteResult {
            role: None,
            change: None,
        }));
    }

    let deleted = sqlx::query("DELETE FROM role_permissions WHERE role_id = $1")
        .bind(id)
        .execute(&mut *connection)
        .await?;
    let inserted = sqlx::query(
        "INSERT INTO role_permissions (role_id, permission_id) SELECT $1, unnest($2::uuid[])",
    )
    .bind(id)
    .bind(ids)
    .execute(&mut *connection)
    .await?;
    if deleted.rows_affected() != current.len() as u64
        || inserted.rows_affected() != ids.len() as u64
    {
        return Err(sqlx::Error::RowNotFound);
    }
    let updated = sqlx::query("UPDATE roles SET updated_at = statement_timestamp() WHERE id = $1")
        .bind(id)
        .execute(connection)
        .await?;
    if updated.rows_affected() != 1 {
        return Err(sqlx::Error::RowNotFound);
    }
    let added = ids
        .iter()
        .copied()
        .filter(|id| current.binary_search(id).is_err())
        .collect();
    let removed = current
        .iter()
        .copied()
        .filter(|id| ids.binary_search(id).is_err())
        .collect();
    written(None, RoleChange::Permissions { added, removed })
}

/// Translate an affected role row or known name collision.
fn role_result(row: Result<RoleRow, sqlx::Error>, change: RoleChange) -> WriteResult {
    match row {
        Ok(row) => written(Some(public_role(row)), change),
        Err(error) if constraint(&error, "roles_name_lower_key") => {
            Ok(ManagementDecision::Rejected(ManagementError::Conflict))
        }
        Err(error) => Err(error),
    }
}

/// Carry the projection and audit difference through the commit boundary.
fn written(role: Option<Role>, change: RoleChange) -> WriteResult {
    Ok(ManagementDecision::Changed(RoleWriteResult {
        role,
        change: Some(change),
    }))
}

/// Map a custom-role write projection to the public role model.
fn public_role((id, name, description): RoleRow) -> Role {
    Role {
        id,
        name,
        description,
        is_builtin: false,
    }
}

/// Identify an expected schema constraint without logging PostgreSQL details.
fn constraint(error: &sqlx::Error, name: &str) -> bool {
    error
        .as_database_error()
        .and_then(|error| error.constraint())
        == Some(name)
}
