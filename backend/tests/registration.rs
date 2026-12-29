//! Registration HTTP contract and PostgreSQL transaction integration tests.

mod common;

use argon2::{Argon2, PasswordHash, PasswordVerifier};
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
    response::Response,
};
use common::{TestResult, with_test_database};
use latch::{app, database, roles::USER_ROLE_ID};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tower::ServiceExt;
use uuid::Uuid;

/// Browser origin accepted by the test router.
const ORIGIN: &str = "https://latch.example.test";
/// Test password with Unicode characters and significant surrounding spaces.
const PASSWORD: &str = "  登入測試-long-password  ";

#[tokio::test]
async fn concurrent_registration_creates_one_account_and_its_default_role() -> TestResult {
    with_test_database(|options| async move {
        let pool = PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        let router = app::router(pool.clone(), ORIGIN);
        let body_one = json!({"email": "   Reader@Example.TEST  ", "password": PASSWORD});
        let body_two = json!({"email": "reader@example.test", "password": PASSWORD});

        let (first, second) =
            tokio::join!(register(&router, body_one), register(&router, body_two));
        let (first, second) = (first?, second?);
        let (created, conflict) = if first.status() == StatusCode::CREATED {
            (first, second)
        } else {
            (second, first)
        };
        assert_eq!(created.status(), StatusCode::CREATED);
        assert_eq!(conflict.status(), StatusCode::CONFLICT);
        assert_eq!(conflict.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(
            json_body(conflict).await?["error"]["code"],
            "email_conflict"
        );
        assert!(!created.headers().contains_key(header::SET_COOKIE));
        assert_eq!(created.headers()[header::CACHE_CONTROL], "no-store");
        let created = json_body(created).await?;
        assert_eq!(created.as_object().expect("user object").len(), 5);
        assert_eq!(created["email"], "reader@example.test");
        assert_eq!(created["is_active"], true);
        for key in ["created_at", "updated_at"] {
            let timestamp =
                OffsetDateTime::parse(created[key].as_str().expect("timestamp string"), &Rfc3339)?;
            assert!(timestamp.offset().is_utc());
        }
        let id: Uuid = created["id"].as_str().expect("user UUID string").parse()?;
        let stored: (Uuid, String, i64) =
            sqlx::query_as("SELECT id, password_hash, auth_version FROM users")
                .fetch_one(&pool)
                .await?;
        assert_eq!(stored.0, id);
        assert_eq!(stored.2, 0);
        assert_eq!(account_count(&pool).await?, 1);
        let phc = PasswordHash::new(&stored.1)?;
        assert_eq!(phc.algorithm.as_str(), "argon2id");
        assert_eq!(phc.params.get_decimal("m"), Some(19_456));
        assert_eq!(phc.params.get_decimal("t"), Some(2));
        assert_eq!(phc.params.get_decimal("p"), Some(1));
        Argon2::default().verify_password(PASSWORD.as_bytes(), &phc)?;
        let assignments: Vec<(Uuid, Uuid)> =
            sqlx::query_as("SELECT user_id, role_id FROM user_roles")
                .fetch_all(&pool)
                .await?;
        assert_eq!(assignments, [(id, USER_ROLE_ID)]);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn registration_rolls_back_if_the_default_role_write_fails() -> TestResult {
    with_test_database(|options| async move {
        let pool = PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        sqlx::query("DELETE FROM roles WHERE id = $1")
            .bind(USER_ROLE_ID)
            .execute(&pool)
            .await?;
        let router = app::router(pool.clone(), ORIGIN);
        let response = register(
            &router,
            json!({"email": "reader@example.test", "password": PASSWORD}),
        )
        .await?;
        assert!(response.status().is_server_error());
        assert_eq!(account_count(&pool).await?, 0);

        sqlx::query("INSERT INTO roles (id, name) VALUES ($1, 'User')")
            .bind(USER_ROLE_ID)
            .execute(&pool)
            .await?;
        sqlx::raw_sql(
            "CREATE FUNCTION skip_default_role() RETURNS trigger
             LANGUAGE plpgsql AS $$ BEGIN RETURN NULL; END; $$;
             CREATE TRIGGER skip_default_role BEFORE INSERT ON user_roles
                 FOR EACH ROW EXECUTE FUNCTION skip_default_role();",
        )
        .execute(&pool)
        .await?;
        let response = register(
            &router,
            json!({"email": "skipped@example.test", "password": PASSWORD}),
        )
        .await?;
        assert!(response.status().is_server_error());
        assert_eq!(account_count(&pool).await?, 0);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn registration_retries_rolled_back_transactions_at_most_twice() -> TestResult {
    with_test_database(|options| async move {
        let pool = PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        sqlx::raw_sql(
            "CREATE SEQUENCE registration_attempts;
             CREATE FUNCTION inject_registration_failure() RETURNS trigger
             LANGUAGE plpgsql AS $$
             BEGIN
                 IF nextval('registration_attempts') <= TG_ARGV[0]::int THEN
                     RAISE EXCEPTION USING ERRCODE = '40001', MESSAGE = 'test rollback';
                 END IF;
                 RETURN NEW;
             END;
             $$;
             CREATE TRIGGER registration_failure BEFORE INSERT ON user_roles
                 FOR EACH ROW EXECUTE FUNCTION inject_registration_failure('2');",
        )
        .execute(&pool)
        .await?;
        let router = app::router(pool.clone(), ORIGIN);
        let response = register(
            &router,
            json!({"email": "retry@example.test", "password": PASSWORD}),
        )
        .await?;
        assert_eq!(response.status(), StatusCode::CREATED);
        let attempts: i64 = sqlx::query_scalar("SELECT last_value FROM registration_attempts")
            .fetch_one(&pool)
            .await?;
        assert_eq!(attempts, 3);
        assert_eq!(account_count(&pool).await?, 1);

        // All three attempts now fail, and none may leave an account.
        sqlx::raw_sql(
            "ALTER SEQUENCE registration_attempts RESTART;
             CREATE OR REPLACE TRIGGER registration_failure BEFORE INSERT ON user_roles
                 FOR EACH ROW EXECUTE FUNCTION inject_registration_failure('100');",
        )
        .execute(&pool)
        .await?;
        let response = register(
            &router,
            json!({"email": "exhausted@example.test", "password": PASSWORD}),
        )
        .await?;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let attempts: i64 = sqlx::query_scalar("SELECT last_value FROM registration_attempts")
            .fetch_one(&pool)
            .await?;
        assert_eq!(attempts, 3);
        assert_eq!(account_count(&pool).await?, 1);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn registration_rejects_invalid_input_and_untrusted_origins() -> TestResult {
    with_test_database(|options| async move {
        let pool = PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        let router = app::router(pool.clone(), ORIGIN);

        for invalid in [
            json!({"email": "not-an-email", "password": PASSWORD}),
            json!({"email": "測試@example.test", "password": PASSWORD}),
            json!({"email": "reader@example.test", "password": "短".repeat(14)}),
            json!({"email": "reader@example.test", "password": "長".repeat(129)}),
            json!({"email": "reader@example.test", "password": PASSWORD, "role_ids": [USER_ROLE_ID.to_string()]}),
        ] {
            assert_eq!(register(&router, invalid).await?.status(), StatusCode::UNPROCESSABLE_ENTITY);
        }

        let body = json!({"email": "reader@example.test", "password": PASSWORD}).to_string();
        for (origin, protection) in [
            (None, Some("1")),
            (Some("null"), Some("1")),
            (Some("https://other.example.test"), Some("1")),
            (Some(ORIGIN), None),
            (Some(ORIGIN), Some("0")),
        ] {
            let request = registration_request(&body, "application/json", origin, protection)?;
            let response = router.clone().oneshot(request).await?;
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
        }

        for (name, value) in [("origin", ORIGIN), ("x-csrf-protection", "1")] {
            let mut request =
                registration_request(&body, "application/json", Some(ORIGIN), Some("1"))?;
            request.headers_mut().append(name, header::HeaderValue::from_static(value));
            let response = router.clone().oneshot(request).await?;
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            assert_eq!(json_body(response).await?["error"]["code"], "csrf_rejected");
        }

        let request =
            registration_request("{", "application/json", Some(ORIGIN), Some("1"))?;
        assert_eq!(router.clone().oneshot(request).await?.status(), StatusCode::BAD_REQUEST);

        let request = registration_request(
            "email=reader@example.test",
            "application/x-www-form-urlencoded",
            Some(ORIGIN),
            Some("1"),
        )?;
        assert_eq!(router.oneshot(request).await?.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_eq!(account_count(&pool).await?, 0);
        Ok(())
    })
    .await
}

/// Send a registration request with JSON and valid origin and CSRF headers.
async fn register(router: &Router, body: Value) -> Result<Response, axum::http::Error> {
    let request = registration_request(
        &body.to_string(),
        "application/json",
        Some(ORIGIN),
        Some("1"),
    )?;
    Ok(router
        .clone()
        .oneshot(request)
        .await
        .expect("infallible router"))
}

/// Build a registration request with independently configurable security headers.
fn registration_request(
    body: &str,
    content_type: &str,
    origin: Option<&str>,
    protection: Option<&str>,
) -> Result<Request<Body>, axum::http::Error> {
    let mut request = Request::post("/auth/register").header(header::CONTENT_TYPE, content_type);
    if let Some(origin) = origin {
        request = request.header(header::ORIGIN, origin);
    }
    if let Some(protection) = protection {
        request = request.header("X-CSRF-Protection", protection);
    }
    request.body(Body::from(body.to_owned()))
}

/// Read and parse a JSON response with a 4 KiB body limit.
async fn json_body(response: Response) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
    let body = to_bytes(response.into_body(), 4096).await?;
    Ok(serde_json::from_slice(&body)?)
}

/// Count the accounts committed to the isolated test database.
async fn account_count(pool: &PgPool) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(pool)
        .await
}
