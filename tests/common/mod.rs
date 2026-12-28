use std::future::Future;

use sqlx::{
    ConnectOptions,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use uuid::Uuid;

pub type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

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
