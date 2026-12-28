//! HTTP checks for PostgreSQL readiness, sanitized errors, and cache policy.

use axum::{
    body::{Body, to_bytes},
    http::{
        Method, Request, StatusCode,
        header::{ALLOW, CACHE_CONTROL},
    },
};
use latch::app::router;
use sqlx::{
    ConnectOptions,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use tower::ServiceExt;
use uuid::Uuid;

#[tokio::test]
async fn closed_pool_returns_a_sanitized_503_with_a_new_request_id()
-> Result<(), Box<dyn std::error::Error>> {
    let pool = PgPoolOptions::new().connect_lazy("postgres://localhost/latch_test")?;
    pool.close().await;
    let response = router(pool, "https://app.example.test")
        .oneshot(
            Request::get("/ready")
                .header("x-request-id", "untrusted")
                .body(Body::empty())?,
        )
        .await?;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(!response.headers().contains_key(CACHE_CONTROL));
    let request_id = Uuid::parse_str(response.headers()["x-request-id"].to_str()?)?;
    assert_eq!(request_id.get_version_num(), 4);
    let body = to_bytes(response.into_body(), 1024).await?;
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body)?,
        serde_json::json!({"error": {"code": "database_unavailable", "message": "Database unavailable"}}),
    );
    Ok(())
}

#[tokio::test]
async fn postgres_readiness_recovers_after_pool_exhaustion()
-> Result<(), Box<dyn std::error::Error>> {
    let url = std::env::var("TEST_DATABASE_URL").map_err(|_| "TEST_DATABASE_URL is required")?;
    let options = url
        .parse::<PgConnectOptions>()
        .map_err(|_| "TEST_DATABASE_URL must be a valid PostgreSQL URL")?;
    if options.get_database() != Some("latch_test") {
        return Err("TEST_DATABASE_URL must point to latch_test".into());
    }
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options.disable_statement_logging())
        .await?;

    let connection = pool.acquire().await?;
    let unavailable = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        router(pool.clone(), "https://app.example.test")
            .oneshot(Request::get("/ready").body(Body::empty())?),
    )
    .await??;
    assert_eq!(unavailable.status(), StatusCode::SERVICE_UNAVAILABLE);
    drop(connection);

    let response = router(pool.clone(), "https://app.example.test")
        .oneshot(Request::get("/ready").body(Body::empty())?)
        .await?;
    pool.close().await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(!response.headers().contains_key(CACHE_CONTROL));
    Uuid::parse_str(response.headers()["x-request-id"].to_str()?)?;
    let body = to_bytes(response.into_body(), 1024).await?;
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body)?,
        serde_json::json!({"status": "ready"}),
    );
    Ok(())
}

#[tokio::test]
async fn router_errors_have_json_codes_request_ids_and_route_cache_policy()
-> Result<(), Box<dyn std::error::Error>> {
    let pool = PgPoolOptions::new().connect_lazy("postgres://localhost/latch_test")?;
    pool.close().await;
    let app = router(pool, "https://app.example.test");
    let mut previous_id = None;
    for (method, path, status, code, cache_control) in [
        (
            Method::POST,
            "/missing",
            StatusCode::NOT_FOUND,
            "not_found",
            None,
        ),
        (
            Method::POST,
            "/ready",
            StatusCode::METHOD_NOT_ALLOWED,
            "method_not_allowed",
            None,
        ),
        (
            Method::POST,
            "/users",
            StatusCode::METHOD_NOT_ALLOWED,
            "method_not_allowed",
            Some("no-store"),
        ),
        (
            Method::GET,
            "/users",
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
            Some("no-store"),
        ),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .body(Body::empty())?,
            )
            .await?;
        assert_eq!(response.status(), status, "{path}");
        assert_eq!(
            response
                .headers()
                .get(CACHE_CONTROL)
                .map(|value| value.as_bytes()),
            cache_control.map(str::as_bytes),
            "{path}",
        );
        if status == StatusCode::METHOD_NOT_ALLOWED {
            assert_eq!(response.headers()[ALLOW], "GET,HEAD");
        }
        let id = Uuid::parse_str(response.headers()["x-request-id"].to_str()?)?;
        assert_ne!(Some(id), previous_id);
        previous_id = Some(id);
        let body = to_bytes(response.into_body(), 1024).await?;
        let body: serde_json::Value = serde_json::from_slice(&body)?;
        assert_eq!(body["error"]["code"], code);
    }
    Ok(())
}
