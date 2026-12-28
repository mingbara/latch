//! Shared PostgreSQL operations and schema lifecycle.
//!
//! Business migrations are embedded in the binary. Session schema creation is
//! handled by the PostgreSQL session store.

use sqlx::{
    Column, Executor, PgPool, Statement, TypeInfo,
    migrate::{Migrate, MigrateError, Migrator},
};
use thiserror::Error;
use tower_sessions_sqlx_store::PostgresStore;

pub(crate) mod read;
pub(crate) mod write;

/// Embedded business migrations shared by initialization and verification.
static MIGRATOR: Migrator = sqlx::migrate!();

/// Database schema startup failures with application-safe display messages.
///
/// Wrapped database errors remain available through the source chain.
#[derive(Debug, Error)]
pub enum DatabaseError {
    /// The SQLx business migration failed.
    #[error("business migration failed")]
    BusinessMigration(#[source] MigrateError),
    /// The session store could not initialize its schema.
    #[error("session migration failed")]
    SessionMigration(#[source] sqlx::Error),
    /// The business migration history could not be read.
    #[error("business migration history check failed")]
    BusinessHistory(#[source] MigrateError),
    /// The business migration is dirty, missing or has a different checksum.
    #[error("business migration {0} is missing or incompatible")]
    BusinessVersion(i64),
    /// A required business table or column could not be read.
    #[error("business schema check failed")]
    BusinessSchema(#[source] sqlx::Error),
    /// The session table could not be read.
    #[error("session schema check failed")]
    SessionSchema(#[source] sqlx::Error),
    /// The session table columns do not match the types expected by the session store.
    #[error("session schema has incompatible column types")]
    SessionColumnTypes,
}

/// Apply business migrations, initialize the session store, and verify both schemas.
///
/// The supplied pool must connect with privileges to perform both schema
/// initialization steps. Each step can be rerun after a prior successful run.
///
/// # Errors
///
/// Returns [`DatabaseError::BusinessMigration`] if business migration fails,
/// [`DatabaseError::SessionMigration`] if session setup fails, or an error from
/// [`verify`] if the resulting database does not pass verification.
pub async fn initialize(pool: &PgPool) -> Result<(), DatabaseError> {
    MIGRATOR
        .run(pool)
        .await
        .map_err(DatabaseError::BusinessMigration)?;
    PostgresStore::new(pool.clone())
        .migrate()
        .await
        .map_err(DatabaseError::SessionMigration)?;
    verify(pool).await
}

/// Verify migration history and required schema projections without changing the database.
///
/// Checks the embedded migration versions and checksums, verifies that the
/// runtime account can query the required business columns, and checks the
/// names and types of the session columns selected by the session store.
///
/// # Errors
///
/// Returns [`DatabaseError::BusinessHistory`] if acquiring a connection or
/// reading migration history fails, or [`DatabaseError::BusinessVersion`] if a
/// migration is dirty, required but missing, or recorded with a different checksum.
/// Returns [`DatabaseError::BusinessSchema`] or [`DatabaseError::SessionSchema`]
/// if a required projection is inaccessible, and [`DatabaseError::SessionColumnTypes`]
/// if the selected session columns have unexpected types.
pub async fn verify(pool: &PgPool) -> Result<(), DatabaseError> {
    let mut connection = pool
        .acquire()
        .await
        .map_err(MigrateError::from)
        .map_err(DatabaseError::BusinessHistory)?;
    if let Some(version) = connection
        .dirty_version()
        .await
        .map_err(DatabaseError::BusinessHistory)?
    {
        return Err(DatabaseError::BusinessVersion(version));
    }
    let applied = connection
        .list_applied_migrations()
        .await
        .map_err(DatabaseError::BusinessHistory)?;
    for migration in MIGRATOR
        .iter()
        .filter(|migration| !migration.migration_type.is_down_migration())
    {
        if !applied.iter().any(|installed| {
            installed.version == migration.version && installed.checksum == migration.checksum
        }) {
            return Err(DatabaseError::BusinessVersion(migration.version));
        }
    }

    sqlx::query(
        "SELECT u.id, u.email, u.password_hash, u.is_active, u.auth_version, u.created_at, u.updated_at,
                r.id, r.name, r.description, r.created_at, r.updated_at,
                p.id, p.name, p.description, ur.user_id, ur.role_id, rp.role_id, rp.permission_id
         FROM users u
         CROSS JOIN roles r
         CROSS JOIN permissions p
         CROSS JOIN user_roles ur
         CROSS JOIN role_permissions rp
         LIMIT 0",
    )
    .execute(&mut *connection)
    .await
    .map_err(DatabaseError::BusinessSchema)?;

    let session = connection
        .prepare("SELECT id, data, expiry_date FROM tower_sessions.session LIMIT 0")
        .await
        .map_err(DatabaseError::SessionSchema)?;
    if !session
        .columns()
        .iter()
        .map(|column| column.type_info().name())
        .eq(["TEXT", "BYTEA", "TIMESTAMPTZ"])
    {
        return Err(DatabaseError::SessionColumnTypes);
    }
    session
        .query()
        .execute(&mut *connection)
        .await
        .map_err(DatabaseError::SessionSchema)?;

    Ok(())
}
