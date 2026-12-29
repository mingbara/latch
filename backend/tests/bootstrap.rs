//! CLI and PostgreSQL integration tests for administrator initialization.

mod common;

use std::process::{Command, Output};

use common::{TestResult, with_test_database};
use latch::{
    database,
    roles::{ADMIN_ROLE_ID, USER_ROLE_ID},
};
use sqlx::{PgPool, postgres::PgPoolOptions};
use uuid::Uuid;

/// Builds an isolated CLI invocation without inheriting server configuration.
fn command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_bootstrap-admin"));
    command.env_clear().env("RUST_LOG", "trace");
    command
}

/// Invokes the binary with the fixture database and one target UUID.
async fn run(database_url: &str, target: Uuid) -> std::io::Result<Output> {
    run_with_log_filter(database_url, target, "trace").await
}

/// Invokes the binary with an explicit tracing filter.
async fn run_with_log_filter(
    database_url: &str,
    target: Uuid,
    log_filter: &str,
) -> std::io::Result<Output> {
    let mut command = command();
    command
        .env("DATABASE_URL", database_url)
        .env("RUST_LOG", log_filter)
        .arg(target.to_string());
    tokio::task::spawn_blocking(move || command.output()).await?
}

/// Reuses the fixture URL settings while selecting the temporary database.
fn database_url(name: &str) -> Result<url::Url, Box<dyn std::error::Error + Send + Sync>> {
    let mut url = url::Url::parse(&std::env::var("TEST_DATABASE_URL")?)
        .map_err(|_| "invalid TEST_DATABASE_URL")?;
    // SQLx lets dbname in the query override the path.
    let options: Vec<_> = url
        .query_pairs()
        .filter(|(key, _)| key != "dbname")
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    url.set_path(name);
    url.query_pairs_mut().clear().extend_pairs(options);
    Ok(url)
}

/// Inserts a target with a default User role and a known account state.
async fn account(pool: &PgPool, is_active: bool) -> Result<Uuid, sqlx::Error> {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, email, password_hash, is_active) VALUES ($1, $2, 'fixture', $3)",
    )
    .bind(id)
    .bind(format!("{id}@example.test"))
    .bind(is_active)
    .execute(pool)
    .await?;
    sqlx::query("INSERT INTO user_roles (user_id, role_id) VALUES ($1, $2)")
        .bind(id)
        .bind(USER_ROLE_ID)
        .execute(pool)
        .await?;
    Ok(id)
}

/// Returns the UUIDs of all accounts with the Admin assignment.
async fn admins(pool: &PgPool) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar("SELECT user_id FROM user_roles WHERE role_id = $1 ORDER BY user_id")
        .bind(ADMIN_ROLE_ID)
        .fetch_all(pool)
        .await
}

/// Verifies a failure status and stable stderr without exposing fixture inputs.
fn assert_rejected(output: Output, message: &str) {
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(message), "{stderr}");
}

#[test]
fn cli_rejects_missing_invalid_and_multiple_arguments_without_echoing_input() -> TestResult {
    for arguments in [
        vec![],
        vec!["private-test-marker"],
        vec![
            "00000000-0000-4000-8000-000000000001",
            "private-test-marker",
        ],
    ] {
        let output = command().args(arguments).output()?;
        assert!(!output.status.success());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("private-test-marker"));
    }
    Ok(())
}

#[tokio::test]
async fn bootstrap_rejects_ineligible_accounts_and_preserves_existing_roles() -> TestResult {
    with_test_database(|options| async move {
        let mut url = database_url(options.get_database().ok_or("missing fixture database")?)?;
        url.query_pairs_mut()
            .append_pair("token", "private-test-marker");
        let pool = PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        let inactive = account(&pool, false).await?;
        let target = account(&pool, true).await?;
        let other = account(&pool, true).await?;

        let missing = run(url.as_str(), Uuid::new_v4()).await?;
        assert!(!String::from_utf8_lossy(&missing.stdout).contains("private-test-marker"));
        assert!(!String::from_utf8_lossy(&missing.stderr).contains("private-test-marker"));
        assert_rejected(missing, "does not exist");
        assert_rejected(run(url.as_str(), inactive).await?, "inactive");
        assert!(admins(&pool).await?.is_empty());
        // An inactive admin must not block promotion of an active target.
        sqlx::query("INSERT INTO user_roles (user_id, role_id) VALUES ($1, $2)")
            .bind(inactive)
            .bind(ADMIN_ROLE_ID)
            .execute(&pool)
            .await?;
        assert_rejected(run(url.as_str(), inactive).await?, "inactive");
        let promoted = run_with_log_filter(url.as_str(), target, "off").await?;
        assert!(promoted.status.success());
        assert_eq!(promoted.stdout, b"Administrator assigned.\n");
        let repeat = run_with_log_filter(url.as_str(), target, "off").await?;
        assert!(repeat.status.success());
        assert_eq!(
            repeat.stdout,
            b"The target user is already an administrator.\n"
        );
        assert_rejected(
            run(url.as_str(), other).await?,
            "another active administrator",
        );

        let user_roles: Vec<Uuid> = sqlx::query_scalar(
            "SELECT role_id FROM user_roles WHERE user_id = $1 ORDER BY role_id",
        )
        .bind(target)
        .fetch_all(&pool)
        .await?;
        assert_eq!(user_roles, [USER_ROLE_ID, ADMIN_ROLE_ID]);
        let mut expected = vec![inactive, target];
        expected.sort_unstable();
        assert_eq!(admins(&pool).await?, expected);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn concurrent_initialization_of_different_targets_promotes_only_one() -> TestResult {
    with_test_database(|options| async move {
        let url = database_url(options.get_database().ok_or("missing fixture database")?)?;
        let pool = PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        let first = account(&pool, true).await?;
        let second = account(&pool, true).await?;

        let (a, b) = tokio::join!(run(url.as_str(), first), run(url.as_str(), second));
        let (a, b) = (a?, b?);
        match (a.status.success(), b.status.success()) {
            (true, false) => {
                assert_rejected(b, "another active administrator");
                assert_eq!(admins(&pool).await?, [first]);
            }
            (false, true) => {
                assert_rejected(a, "another active administrator");
                assert_eq!(admins(&pool).await?, [second]);
            }
            _ => panic!("expected one successful promotion"),
        }
        Ok(())
    })
    .await
}

#[tokio::test]
async fn bootstrap_rolls_back_a_suppressed_insert_and_retries_a_confirmed_abort() -> TestResult {
    with_test_database(|options| async move {
        let url = database_url(options.get_database().ok_or("missing fixture database")?)?;
        let pool = PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        let target = account(&pool, true).await?;
        sqlx::raw_sql(
            "CREATE TABLE assignment_attempts (user_id uuid);
             CREATE SEQUENCE assignment_attempt_count;
             CREATE FUNCTION inject_assignment_error() RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN
                 INSERT INTO assignment_attempts VALUES (NEW.user_id);
                 RETURN NULL;
             END;
             $$;
             CREATE TRIGGER inject_assignment_error BEFORE INSERT ON user_roles
             FOR EACH ROW EXECUTE FUNCTION inject_assignment_error();",
        )
        .execute(&pool)
        .await?;

        assert_rejected(run(url.as_str(), target).await?, "unavailable");
        assert!(admins(&pool).await?.is_empty());
        let attempts: i64 = sqlx::query_scalar("SELECT count(*) FROM assignment_attempts")
            .fetch_one(&pool)
            .await?;
        assert_eq!(attempts, 0);
        sqlx::raw_sql(
            "CREATE OR REPLACE FUNCTION inject_assignment_error() RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN
                 IF nextval('assignment_attempt_count') = 1 THEN
                     RAISE EXCEPTION SQLSTATE '40001';
                 END IF;
                 RETURN NEW;
             END;
             $$;",
        )
        .execute(&pool)
        .await?;

        let output = run(url.as_str(), target).await?;
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let attempts: i64 = sqlx::query_scalar("SELECT last_value FROM assignment_attempt_count")
            .fetch_one(&pool)
            .await?;
        assert_eq!(attempts, 2);
        assert_eq!(admins(&pool).await?, [target]);
        Ok(())
    })
    .await
}
