//! Live authorization checks against committed role assignments.

/// Permission lookup adapter for the primary database.
#[derive(Clone)]
pub(crate) struct PgPermissions(pub(crate) sqlx::PgPool);

/// Resolve effective permissions without caching grants in the session.
impl PgPermissions {
    /// Check whether any assigned role grants the requested permission.
    pub(crate) async fn allows(&self, actor: uuid::Uuid, code: &str) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM user_roles ur
          JOIN role_permissions rp ON ur.role_id=rp.role_id
          JOIN permissions p ON p.id=rp.permission_id
          WHERE ur.user_id=$1 AND p.name=$2)",
        )
        .bind(actor)
        .bind(code)
        .fetch_one(&self.0)
        .await
    }
}
