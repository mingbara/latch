use sqlx::PgConnection;
use uuid::Uuid;

use super::USER_ROLE_ID;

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
