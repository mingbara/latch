//! PostgreSQL writes owned by the users module.

use sqlx::PgConnection;
use uuid::Uuid;

use super::User;

/// Inserts an account through the caller’s connection and returns its public fields.
///
/// An email conflict produces no row. The caller controls the transaction.
///
/// # Errors
///
/// Propagates database failures while writing or reading the inserted row.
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
