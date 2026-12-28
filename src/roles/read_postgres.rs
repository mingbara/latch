//! PostgreSQL queries for public roles and their explicit permission assignments.

use sqlx::PgPool;
use uuid::Uuid;

use super::{
    ADMIN_ROLE_ID, USER_ROLE_ID,
    model::{Role, RoleDetail},
    query::RoleQueries,
};
use crate::query::{PageWindow, QueryUnavailable};

/// Role directory PostgreSQL adapter.
#[derive(Clone)]
pub(crate) struct PgRoles(
    /// The primary database pool used for directory reads.
    pub(crate) PgPool,
);

/// Reads role data in consistent snapshots.
impl RoleQueries for PgRoles {
    /// Read role fields and the directory count in one read-only transaction.
    async fn page(&self, window: &PageWindow) -> Result<(Vec<Role>, i64), QueryUnavailable> {
        let mut tx = self.0.begin().await.map_err(|_| QueryUnavailable)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *tx)
            .await
            .map_err(|_| QueryUnavailable)?;
        let total = sqlx::query_scalar("SELECT count(*) FROM roles")
            .fetch_one(&mut *tx)
            .await
            .map_err(|_| QueryUnavailable)?;
        let rows = sqlx::query_as(
            "SELECT id, name, description
             FROM roles ORDER BY created_at, id LIMIT $1 OFFSET $2",
        )
        .bind(window.limit())
        .bind(window.offset())
        .fetch_all(&mut *tx)
        .await
        .map_err(|_| QueryUnavailable)?;
        tx.commit().await.map_err(|_| QueryUnavailable)?;
        Ok((
            rows.into_iter()
                .map(|(id, name, description)| role(id, name, description))
                .collect(),
            total,
        ))
    }

    /// Read a role and its explicit permission assignments in one statement.
    async fn detail(&self, id: Uuid) -> Result<Option<RoleDetail>, QueryUnavailable> {
        let row = sqlx::query_as(
            "SELECT id, name, description,
                    ARRAY(SELECT permission_id FROM role_permissions
                          WHERE role_id = roles.id ORDER BY permission_id)
             FROM roles WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&self.0)
        .await
        .map_err(|_| QueryUnavailable)?;
        Ok(
            row.map(|(id, name, description, permission_ids)| RoleDetail {
                role: role(id, name, description),
                permission_ids,
            }),
        )
    }
}

/// Derive built-in status from the persisted immutable identifiers.
fn role(id: Uuid, name: String, description: Option<String>) -> Role {
    Role {
        id,
        name,
        description,
        is_builtin: matches!(id, ADMIN_ROLE_ID | USER_ROLE_ID),
    }
}
