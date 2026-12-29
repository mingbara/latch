//! PostgreSQL integration checks for schema startup, seed data, and constraints.

mod common;

use latch::{
    database::{DatabaseError, initialize, verify},
    permissions,
    roles::{ADMIN_ROLE_ID, USER_ROLE_ID},
};
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions, PgQueryResult},
};
use uuid::Uuid;

use common::{TestResult, with_test_database};

#[tokio::test]
async fn initializes_a_fresh_database_and_preserves_it_on_restart() -> TestResult {
    with_test_database(check_database).await
}

/// Exercise startup from an empty database through a restart and read-only verification.
async fn check_database(options: PgConnectOptions) -> TestResult {
    let pool = PgPoolOptions::new().connect_with(options.clone()).await?;
    assert!(matches!(
        verify(&pool).await,
        Err(DatabaseError::BusinessHistory(_))
    ));

    initialize(&pool).await?;
    sqlx::query("DROP INDEX tower_sessions.latch_session_expiry_idx")
        .execute(&pool)
        .await?;
    sqlx::query(
        "INSERT INTO tower_sessions.session (id, data, expiry_date)
         VALUES ('existing-session', ''::bytea, now() + interval '1 hour')",
    )
    .execute(&pool)
    .await?;
    pool.close().await;

    let pool = PgPoolOptions::new().connect_with(options.clone()).await?;
    initialize(&pool).await?;
    let expiry_index: Option<String> = sqlx::query_scalar(
        "SELECT indexdef FROM pg_indexes
         WHERE schemaname = 'tower_sessions' AND tablename = 'session'
           AND indexname = 'latch_session_expiry_idx'",
    )
    .fetch_optional(&pool)
    .await?;
    assert!(
        expiry_index.is_some_and(|definition| definition.ends_with("USING btree (expiry_date)"))
    );
    let session_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM tower_sessions.session WHERE id = 'existing-session'",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(session_count, 1);
    initialize(&pool).await?;

    sqlx::query("DROP INDEX tower_sessions.latch_session_expiry_idx")
        .execute(&pool)
        .await?;
    sqlx::query(
        "CREATE INDEX latch_session_expiry_idx ON tower_sessions.session (id, expiry_date)",
    )
    .execute(&pool)
    .await?;
    assert!(matches!(
        initialize(&pool).await,
        Err(DatabaseError::SessionExpiryIndex)
    ));
    sqlx::query("DROP INDEX tower_sessions.latch_session_expiry_idx")
        .execute(&pool)
        .await?;

    let read_only = PgPoolOptions::new()
        .connect_with(
            options
                .clone()
                .options([("default_transaction_read_only", "on")]),
        )
        .await?;
    verify(&read_only).await?;
    read_only.close().await;
    initialize(&pool).await?;

    let roles: Vec<(Uuid, String)> = sqlx::query_as("SELECT id, name FROM roles ORDER BY name")
        .fetch_all(&pool)
        .await?;
    assert_eq!(
        roles,
        [
            (ADMIN_ROLE_ID, "Admin".into()),
            (USER_ROLE_ID, "User".into())
        ]
    );

    let mut expected = permissions::CATALOG;
    expected.sort_unstable();
    let catalog: Vec<String> = sqlx::query_scalar("SELECT name FROM permissions ORDER BY name")
        .fetch_all(&pool)
        .await?;
    assert_eq!(catalog, expected);
    let admin_grants: Vec<String> = sqlx::query_scalar(
        "SELECT p.name FROM role_permissions rp JOIN permissions p ON p.id = rp.permission_id
         WHERE rp.role_id = $1 ORDER BY p.name",
    )
    .bind(ADMIN_ROLE_ID)
    .fetch_all(&pool)
    .await?;
    assert_eq!(admin_grants, catalog);
    let default_grants: i64 =
        sqlx::query_scalar("SELECT count(*) FROM role_permissions WHERE role_id = $1")
            .bind(USER_ROLE_ID)
            .fetch_one(&pool)
            .await?;
    assert_eq!(default_grants, 0);

    check_constraints(&pool).await?;

    sqlx::query("ALTER TABLE tower_sessions.session ALTER COLUMN data TYPE TEXT")
        .execute(&pool)
        .await?;
    pool.close().await;
    let pool = PgPoolOptions::new().connect_with(options).await?;
    assert!(matches!(
        verify(&pool).await,
        Err(DatabaseError::SessionColumnTypes)
    ));
    sqlx::query("DROP TABLE user_roles").execute(&pool).await?;
    assert!(matches!(
        verify(&pool).await,
        Err(DatabaseError::BusinessSchema(_))
    ));
    sqlx::query("UPDATE _sqlx_migrations SET checksum = '\\x00' WHERE version = 1")
        .execute(&pool)
        .await?;
    assert!(matches!(
        verify(&pool).await,
        Err(DatabaseError::BusinessVersion(1))
    ));
    pool.close().await;
    Ok(())
}

/// Check the account and role constraints using direct operations on the test schema.
async fn check_constraints(pool: &PgPool) -> TestResult {
    let insert_user = "INSERT INTO users (id, email, password_hash) VALUES ($1, $2, 'fixture')";
    let user = Uuid::new_v4();
    for invalid in ["Upper@example.test", " a@example.test", "ñe@example.test"] {
        assert_sqlstate(
            sqlx::query(insert_user)
                .bind(user)
                .bind(invalid)
                .execute(pool)
                .await,
            "23514",
        );
    }
    sqlx::query(insert_user)
        .bind(user)
        .bind("user@example.test")
        .execute(pool)
        .await?;
    let defaults: (bool, i64) =
        sqlx::query_as("SELECT is_active, auth_version FROM users WHERE id = $1")
            .bind(user)
            .fetch_one(pool)
            .await?;
    assert_eq!(defaults, (true, 0));
    assert_sqlstate(
        sqlx::query(insert_user)
            .bind(Uuid::new_v4())
            .bind("user@example.test")
            .execute(pool)
            .await,
        "23505",
    );
    let duplicate_role = sqlx::query("INSERT INTO roles (id, name) VALUES ($1, 'uSeR')")
        .bind(Uuid::new_v4())
        .execute(pool)
        .await;
    assert_sqlstate(duplicate_role, "23505");

    let role = Uuid::new_v4();
    sqlx::query("INSERT INTO roles (id, name) VALUES ($1, 'Reader')")
        .bind(role)
        .execute(pool)
        .await?;
    let assign_role = "INSERT INTO user_roles (user_id, role_id) VALUES ($1, $2)";
    assert_sqlstate(
        sqlx::query(assign_role)
            .bind(user)
            .bind(Uuid::new_v4())
            .execute(pool)
            .await,
        "23503",
    );
    sqlx::query(assign_role)
        .bind(user)
        .bind(role)
        .execute(pool)
        .await?;
    assert_sqlstate(
        sqlx::query(assign_role)
            .bind(user)
            .bind(role)
            .execute(pool)
            .await,
        "23505",
    );
    let delete_role = "DELETE FROM roles WHERE id = $1";
    assert_sqlstate(
        sqlx::query(delete_role).bind(role).execute(pool).await,
        "23503",
    );
    let grant = "INSERT INTO role_permissions (role_id, permission_id)
                 SELECT $1, id FROM permissions WHERE name = $2";
    sqlx::query(grant)
        .bind(role)
        .bind(permissions::USERS_READ)
        .execute(pool)
        .await?;
    assert_sqlstate(
        sqlx::query(grant)
            .bind(role)
            .bind(permissions::USERS_READ)
            .execute(pool)
            .await,
        "23505",
    );

    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(user)
        .execute(pool)
        .await?;
    sqlx::query(delete_role).bind(role).execute(pool).await?;
    let remaining: i64 =
        sqlx::query_scalar("SELECT count(*) FROM role_permissions WHERE role_id = $1")
            .bind(role)
            .fetch_one(pool)
            .await?;
    assert_eq!(remaining, 0);
    Ok(())
}

/// Assert that a rejected PostgreSQL statement reports the expected SQLSTATE.
fn assert_sqlstate(result: Result<PgQueryResult, sqlx::Error>, expected: &str) {
    let error = result.expect_err("the statement should violate a database constraint");
    assert_eq!(
        error
            .as_database_error()
            .and_then(|error| error.code())
            .as_deref(),
        Some(expected),
    );
}
