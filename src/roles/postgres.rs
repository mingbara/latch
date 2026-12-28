//! PostgreSQL writes owned by the roles module.

use sqlx::PgConnection;
use uuid::Uuid;

use super::USER_ROLE_ID;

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
    let inserted = sqlx::query("INSERT INTO user_roles (user_id, role_id) VALUES ($1, $2)")
        .bind(user_id)
        .bind(USER_ROLE_ID)
        .execute(connection)
        .await?;
    if inserted.rows_affected() != 1 {
        return Err(sqlx::Error::RowNotFound);
    }
    Ok(())
}
