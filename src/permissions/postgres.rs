//! PostgreSQL reads of committed permission catalog entries and role assignments.

use sqlx::PgPool;
use uuid::Uuid;

use crate::database::read::observe_read;

use super::{
    PermissionQueryError,
    model::Permission,
    query::{EffectivePermissions, PermissionCatalog},
};

/// Permission lookup adapter for the primary PostgreSQL database.
#[derive(Clone)]
pub struct PgPermissions(
    /// The primary database pool.
    PgPool,
);

/// Builds the lookup adapter and exposes its authorization check.
impl PgPermissions {
    /// Use the provided primary database pool for permission lookups.
    pub fn new(pool: PgPool) -> Self {
        Self(pool)
    }

    /// Check whether any assigned role grants the permission to the authenticated actor.
    ///
    /// # Errors
    ///
    /// Returns [`PermissionQueryError`] if the backing store cannot complete the lookup.
    pub async fn allows(&self, actor: Uuid, code: &str) -> Result<bool, PermissionQueryError> {
        EffectivePermissions::allows(self, actor, code).await
    }
}

/// Resolve effective permissions without caching grants in the session.
impl EffectivePermissions for PgPermissions {
    /// Check the committed assignment and grant tables on the primary connection.
    async fn allows(&self, actor: Uuid, code: &str) -> Result<bool, PermissionQueryError> {
        observe_read(&self.0, "permissions.allows", async |connection| {
            sqlx::query_scalar(
                "SELECT EXISTS(
                     SELECT 1 FROM user_roles ur
                     JOIN role_permissions rp ON ur.role_id = rp.role_id
                     JOIN permissions p ON p.id = rp.permission_id
                     WHERE ur.user_id = $1 AND p.name = $2
                 )",
            )
            .bind(actor)
            .bind(code)
            .fetch_one(connection)
            .await
        })
        .await
        .map_err(|_| PermissionQueryError)
    }
}

/// Load the catalog independently of any one actor's effective grants.
impl PermissionCatalog for PgPermissions {
    /// Query public catalog fields in ascending name order.
    async fn catalog(&self) -> Result<Vec<Permission>, PermissionQueryError> {
        let rows = observe_read(&self.0, "permissions.catalog", async |connection| {
            sqlx::query_as("SELECT id, name, description FROM permissions ORDER BY name")
                .fetch_all(connection)
                .await
        })
        .await
        .map_err(|_| PermissionQueryError)?;
        Ok(rows
            .into_iter()
            .map(|(id, name, description)| Permission {
                id,
                name,
                description,
            })
            .collect())
    }
}
