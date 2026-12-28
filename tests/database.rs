use latch::{
    database::{DatabaseError, initialize, verify},
    permissions,
    roles::{ADMIN_ROLE_ID, USER_ROLE_ID},
};
use sqlx::{
    ConnectOptions, PgPool,
    postgres::{PgConnectOptions, PgPoolOptions, PgQueryResult},
};
use uuid::Uuid;

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

#[tokio::test]
async fn initializes_a_fresh_database_and_preserves_it_on_restart() -> TestResult {
    let url = std::env::var("TEST_DATABASE_URL").map_err(|_| "TEST_DATABASE_URL is required")?;
    let options: PgConnectOptions = url
        .parse()
        .map_err(|_| "TEST_DATABASE_URL must be a valid PostgreSQL URL")?;
    if options.get_database() != Some("latch_test") {
        return Err("TEST_DATABASE_URL must point to latch_test".into());
    }
    let options = options.disable_statement_logging();
    let control = PgPoolOptions::new().connect_with(options.clone()).await?;
    let database = format!("latch_test_{}", Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE DATABASE {database} TEMPLATE template0"))
        .execute(&control)
        .await?;

    // Keep cleanup outside the task so it also runs after a failed assertion.
    let result = tokio::spawn(check_database(options.database(&database))).await;
    sqlx::query(&format!("DROP DATABASE {database} WITH (FORCE)"))
        .execute(&control)
        .await?;
    result?
}

async fn check_database(options: PgConnectOptions) -> TestResult {
    let pool = PgPoolOptions::new().connect_with(options.clone()).await?;
    assert!(matches!(
        verify(&pool).await,
        Err(DatabaseError::BusinessHistory(_))
    ));

    initialize(&pool).await?;
    pool.close().await;

    let pool = PgPoolOptions::new().connect_with(options.clone()).await?;
    initialize(&pool).await?;

    let read_only = PgPoolOptions::new()
        .connect_with(
            options
                .clone()
                .options([("default_transaction_read_only", "on")]),
        )
        .await?;
    verify(&read_only).await?;
    read_only.close().await;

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
