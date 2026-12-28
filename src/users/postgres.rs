//! PostgreSQL account queries and writes owned by the users module.

use sqlx::PgConnection;
use uuid::Uuid;

use super::{User, model::UserDetail, query::UserQueries};
use crate::query::{PageWindow, QueryUnavailable};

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

/// Reads the password and version in one snapshot, including for inactive accounts.
///
/// # Errors
///
/// Propagates database failures while reading the account.
pub(crate) async fn credentials(
    pool: &sqlx::PgPool,
    email: &str,
) -> Result<Option<super::Credentials>, sqlx::Error> {
    let row = sqlx::query_as("SELECT id, auth_version, password_hash FROM users WHERE email = $1")
        .bind(email)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(
        |(user_id, auth_version, password_hash)| super::Credentials {
            user_id,
            auth_version,
            password_hash,
        },
    ))
}

/// Checks whether the account is active and still matches the authenticated version.
///
/// # Errors
///
/// Propagates database failures while checking account state.
pub(crate) async fn is_current(
    pool: &sqlx::PgPool,
    user_id: Uuid,
    auth_version: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM users WHERE id = $1 AND auth_version = $2 AND is_active
         )",
    )
    .bind(user_id)
    .bind(auth_version)
    .fetch_one(pool)
    .await
}

/// Gets the password hash for an active account at the authenticated version.
///
/// # Errors
///
/// Propagates database failures while reading the password hash.
pub(crate) async fn active_password_hash(
    pool: &sqlx::PgPool,
    user_id: Uuid,
    auth_version: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT password_hash FROM users WHERE id = $1 AND auth_version = $2 AND is_active",
    )
    .bind(user_id)
    .bind(auth_version)
    .fetch_optional(pool)
    .await
}

/// Changes the hash and increments the version atomically on the supplied connection.
///
/// A false result means the active account version did not match. The caller
/// controls the transaction and commits a successful update.
///
/// # Errors
///
/// Propagates database failures while updating the account.
pub(crate) async fn replace_password(
    connection: &mut PgConnection,
    user_id: Uuid,
    auth_version: i64,
    password_hash: &str,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        "UPDATE users
         SET password_hash = $3, auth_version = auth_version + 1, updated_at = now()
         WHERE id = $1 AND auth_version = $2 AND is_active",
    )
    .bind(user_id)
    .bind(auth_version)
    .bind(password_hash)
    .execute(connection)
    .await?;
    Ok(result.rows_affected() == 1)
}

/// Read-only account directory adapter.
#[derive(Clone)]
pub(crate) struct PgUsers(
    /// The primary database pool used for directory reads.
    pub(crate) sqlx::PgPool,
);

/// Read public account fields and assignments without loading credentials.
impl UserQueries for PgUsers {
    /// Read the page and its count in a read-only snapshot.
    async fn page(&self, window: &PageWindow) -> Result<(Vec<User>, i64), QueryUnavailable> {
        let mut tx = self.0.begin().await.map_err(|_| QueryUnavailable)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *tx)
            .await
            .map_err(|_| QueryUnavailable)?;
        let total = sqlx::query_scalar("SELECT count(*) FROM users")
            .fetch_one(&mut *tx)
            .await
            .map_err(|_| QueryUnavailable)?;
        let rows = sqlx::query_as(
            "SELECT id, email, is_active, created_at, updated_at
             FROM users ORDER BY created_at, id LIMIT $1 OFFSET $2",
        )
        .bind(window.limit())
        .bind(window.offset())
        .fetch_all(&mut *tx)
        .await
        .map_err(|_| QueryUnavailable)?;
        tx.commit().await.map_err(|_| QueryUnavailable)?;
        let users = rows
            .into_iter()
            .map(|(id, email, is_active, created_at, updated_at)| User {
                id,
                email,
                is_active,
                created_at,
                updated_at,
            })
            .collect();
        Ok((users, total))
    }

    /// Read the account and its role IDs in one statement snapshot.
    async fn detail(&self, id: Uuid) -> Result<Option<UserDetail>, QueryUnavailable> {
        let row = sqlx::query_as(
            "SELECT id, email, is_active, created_at, updated_at,
                    ARRAY(SELECT role_id FROM user_roles WHERE user_id = users.id ORDER BY role_id)
             FROM users WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&self.0)
        .await
        .map_err(|_| QueryUnavailable)?;
        Ok(row.map(
            |(id, email, is_active, created_at, updated_at, role_ids)| UserDetail {
                user: User {
                    id,
                    email,
                    is_active,
                    created_at,
                    updated_at,
                },
                role_ids,
            },
        ))
    }
}

/// Locks the target account and loads its public fields for a management write.
///
/// The caller must first hold the administrator lock and owns the transaction.
pub(super) async fn lock_user(
    connection: &mut PgConnection,
    id: Uuid,
) -> Result<Option<User>, sqlx::Error> {
    let row = sqlx::query_as(
        "SELECT id, email, is_active, created_at, updated_at
         FROM users WHERE id = $1 FOR NO KEY UPDATE",
    )
    .bind(id)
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

/// Locks the target of a role assignment and returns its activity flag, if present.
///
/// The caller must first hold the administrator lock and owns the transaction.
///
/// # Errors
///
/// Propagates failures while locking or reading the account.
pub(crate) async fn lock_activity(
    connection: &mut PgConnection,
    id: Uuid,
) -> Result<Option<bool>, sqlx::Error> {
    sqlx::query_scalar("SELECT is_active FROM users WHERE id = $1 FOR NO KEY UPDATE")
        .bind(id)
        .fetch_optional(connection)
        .await
}
