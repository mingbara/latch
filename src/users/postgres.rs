use sqlx::PgConnection;
use uuid::Uuid;

use super::User;

pub(crate) async fn insert(
    connection: &mut PgConnection,
    id: Uuid,
    email: &str,
    password_hash: &str,
) -> Result<Option<User>, sqlx::Error> {
    let row = sqlx::query_as(
        "INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)
         ON CONFLICT (email) DO NOTHING
         RETURNING id, email, is_active, created_at, updated_at",
    )
    .bind(id)
    .bind(email)
    .bind(password_hash)
    .fetch_optional(connection)
    .await?;
    Ok(
        row.map(|(id, email, is_active, created_at, updated_at)| User {
            id,
            email,
            is_active,
            created_at,
            updated_at,
        }),
    )
}
