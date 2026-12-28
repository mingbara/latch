//! Disposable PostgreSQL fixtures for integration tests.

use std::future::Future;

use sqlx::{
    ConnectOptions,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use uuid::Uuid;

/// Result shared by asynchronous fixtures and integration tests.
pub type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

/// Run a test against a fresh PostgreSQL database and drop it afterward.
///
/// `TEST_DATABASE_URL` must name the dedicated `latch_test` control database
/// and use a role that can create databases. The test receives a randomly named
/// database created from `template0`. Cleanup also runs if the test task panics.
///
/// # Errors
///
/// Returns an error if settings are missing or invalid, the database cannot be
/// created or dropped, or the test task fails or panics.
pub async fn with_test_database<Fut>(test: impl FnOnce(PgConnectOptions) -> Fut) -> TestResult
where
    Fut: Future<Output = TestResult> + Send + 'static,
{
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
    let result = tokio::spawn(test(options.database(&database))).await;
    sqlx::query(&format!("DROP DATABASE {database} WITH (FORCE)"))
        .execute(&control)
        .await?;
    result?
}
