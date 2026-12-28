//! HTTP authentication and persisted session integration tests.

mod common;

use std::{net::SocketAddr, time::Duration};

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::ConnectInfo,
    http::{Method, Request, StatusCode, header},
    response::Response,
};
use common::{TestResult, with_test_database};
use latch::{app, database};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tower::ServiceExt;
use tower_sessions_core::session_store::SessionStore;
use tower_sessions_sqlx_store::PostgresStore;

/// Error type shared by the HTTP and persistence fixture helpers.
type TestError = Box<dyn std::error::Error + Send + Sync>;

/// Canonical HTTPS origin accepted by the router.
const ORIGIN: &str = "https://latch.example.test";
/// Test account identifier.
const EMAIL: &str = "reader@example.test";
/// Password with Unicode and significant whitespace.
const PASSWORD: &str = "  原始-password-example  ";
/// Replacement password for password change tests.
const NEW_PASSWORD: &str = "replacement-password-example";

/// Send an auth request with the trusted origin and CSRF header.
async fn request(
    router: &Router,
    method: Method,
    path: &str,
    body: Option<Value>,
    cookie: Option<&str>,
) -> Result<Response, TestError> {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header(header::ORIGIN, ORIGIN)
        .header("x-csrf-protection", "1");
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, cookie);
    }
    let body = match body {
        Some(value) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(value.to_string())
        }
        None => Body::empty(),
    };
    let response = router.clone().oneshot(builder.body(body)?).await?;
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    Ok(response)
}

/// Create one account through the public registration route.
async fn register(router: &Router) -> TestResult {
    let response = request(
        router,
        Method::POST,
        "/auth/register",
        Some(json!({"email": EMAIL, "password": PASSWORD})),
        None,
    )
    .await?;
    assert_eq!(response.status(), StatusCode::CREATED);
    assert!(!response.headers().contains_key(header::SET_COOKIE));
    Ok(())
}

/// Send credentials and optionally present a previous session.
async fn login(
    router: &Router,
    email: &str,
    password: &str,
    cookie: Option<&str>,
) -> Result<Response, TestError> {
    request(
        router,
        Method::POST,
        "/auth/login",
        Some(json!({"email": email, "password": password})),
        cookie,
    )
    .await
}

/// Fetch the account associated with a browser cookie.
async fn me(router: &Router, cookie: Option<&str>) -> Result<Response, TestError> {
    request(router, Method::GET, "/auth/me", None, cookie).await
}

/// Revoke the session presented by the browser.
async fn logout(router: &Router, cookie: Option<&str>) -> Result<Response, TestError> {
    request(router, Method::POST, "/auth/logout", None, cookie).await
}

/// Submit a password change using an authenticated session.
async fn change_password(
    router: &Router,
    cookie: &str,
    current: &str,
    replacement: &str,
) -> Result<Response, TestError> {
    request(
        router,
        Method::PUT,
        "/auth/password",
        Some(json!({"current_password": current, "new_password": replacement})),
        Some(cookie),
    )
    .await
}

/// Extract the browser cookie pair and enforce the production security attributes.
fn session_cookie(response: &Response) -> &str {
    let value = response.headers()[header::SET_COOKIE]
        .to_str()
        .expect("valid cookie");
    let mut fields = value.split("; ");
    let pair = fields.next().expect("cookie pair");
    let attributes: Vec<_> = fields.collect();
    assert!(pair.starts_with("latch_session="));
    for required in ["HttpOnly", "Secure", "SameSite=Lax", "Path=/"] {
        assert!(
            attributes
                .iter()
                .any(|attr| attr.eq_ignore_ascii_case(required))
        );
    }
    assert!(
        !attributes
            .iter()
            .any(|attr| attr.to_ascii_lowercase().starts_with("domain="))
    );
    pair
}

/// Confirm the server instructed the browser to remove the session cookie.
fn assert_cookie_removed(response: &Response) {
    assert_eq!(session_cookie(response), "latch_session=");
    let cookie = response.headers()[header::SET_COOKIE]
        .to_str()
        .expect("valid cookie");
    assert!(
        cookie
            .split("; ")
            .any(|attr| attr.eq_ignore_ascii_case("Max-Age=0"))
    );
}

/// Look up the storage identifier encoded in the HTTP cookie pair.
fn session_id(cookie: &str) -> &str {
    cookie
        .strip_prefix("latch_session=")
        .expect("session cookie")
}

/// Decode a bounded JSON response.
async fn body_json(response: Response) -> Result<Value, TestError> {
    Ok(serde_json::from_slice(
        &to_bytes(response.into_body(), 4096).await?,
    )?)
}

#[tokio::test]
async fn login_rotates_session_and_me_reads_current_roles() -> TestResult {
    with_test_database(|options| async move {
        let pool = PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        let router = app::router(pool.clone(), ORIGIN);
        register(&router).await?;
        assert_eq!(me(&router, None).await?.status(), StatusCode::UNAUTHORIZED);

        let first = login(&router, " Reader@EXAMPLE.TEST ", PASSWORD, None).await?;
        assert_eq!(first.status(), StatusCode::OK);
        let first_cookie = session_cookie(&first).to_owned();
        let profile = body_json(first).await?;
        assert_eq!(profile.as_object().expect("Me object").len(), 7);
        assert_eq!(profile["email"], EMAIL);
        assert_eq!(profile["is_active"], true);
        assert_eq!(profile["roles"], json!(["User"]));
        assert_eq!(profile["permissions"], json!([]));
        assert_eq!(body_json(me(&router, Some(&first_cookie)).await?).await?, profile);

        let rotated = login(&router, EMAIL, PASSWORD, Some(&first_cookie)).await?;
        assert_eq!(rotated.status(), StatusCode::OK);
        let rotated_cookie = session_cookie(&rotated);
        assert_ne!(rotated_cookie, first_cookie);
        assert_eq!(me(&router, Some(&first_cookie)).await?.status(), StatusCode::UNAUTHORIZED);

        sqlx::query("INSERT INTO user_roles SELECT users.id, roles.id FROM users CROSS JOIN roles WHERE roles.name = 'Admin'")
            .execute(&pool).await?;
        let response = me(&router, Some(rotated_cookie)).await?;
        assert_eq!(response.status(), StatusCode::OK);
        let profile = body_json(response).await?;
        assert_eq!(profile["roles"], json!(["Admin", "User"]));
        assert_eq!(profile["permissions"].as_array().expect("permission names").len(), 8);
        Ok(())
    }).await
}

#[tokio::test]
async fn bad_password_unknown_account_and_inactive_account_have_identical_errors() -> TestResult {
    with_test_database(|options| async move {
        let pool = PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        let router = app::router(pool.clone(), ORIGIN);
        register(&router).await?;
        let mut failures = Vec::new();
        for (email, password) in [
            (EMAIL, NEW_PASSWORD),
            ("missing@example.test", PASSWORD),
            (EMAIL, PASSWORD),
        ] {
            if (email, password) == (EMAIL, PASSWORD) {
                sqlx::query("UPDATE users SET is_active = false")
                    .execute(&pool)
                    .await?;
            }
            let failure = login(&router, email, password, None).await?;
            assert_eq!(failure.status(), StatusCode::UNAUTHORIZED);
            assert!(!failure.headers().contains_key(header::SET_COOKIE));
            failures.push(body_json(failure).await?);
        }
        assert_eq!(failures[0], failures[1]);
        assert_eq!(failures[1], failures[2]);
        assert_eq!(failures[0].as_object().expect("error envelope").len(), 1);
        assert_eq!(
            failures[0]["error"]
                .as_object()
                .expect("error object")
                .len(),
            2
        );
        Ok(())
    })
    .await
}

#[tokio::test]
async fn device_logout_preserves_other_devices_and_password_change_revokes_all() -> TestResult {
    with_test_database(|options| async move {
        let pool = PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        let router = app::router(pool.clone(), ORIGIN);
        register(&router).await?;
        let first = login(&router, EMAIL, PASSWORD, None).await?;
        let second = login(&router, EMAIL, PASSWORD, None).await?;
        let first = session_cookie(&first);
        let second = session_cookie(&second);
        assert_ne!(first, second);
        for _ in 0..2 {
            let response = logout(&router, Some(first)).await?;
            assert_eq!(response.status(), StatusCode::NO_CONTENT);
            assert_cookie_removed(&response);
        }
        assert_eq!(
            logout(&router, None).await?.status(),
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            me(&router, Some(first)).await?.status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(me(&router, Some(second)).await?.status(), StatusCode::OK);
        let third = login(&router, EMAIL, PASSWORD, None).await?;
        let third = session_cookie(&third);

        assert_eq!(
            change_password(&router, second, NEW_PASSWORD, NEW_PASSWORD)
                .await?
                .status(),
            StatusCode::FORBIDDEN
        );
        let version: i64 = sqlx::query_scalar("SELECT auth_version FROM users")
            .fetch_one(&pool)
            .await?;
        assert_eq!(version, 0);
        let response = change_password(&router, second, PASSWORD, NEW_PASSWORD).await?;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert_cookie_removed(&response);
        assert_eq!(
            me(&router, Some(second)).await?.status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            me(&router, Some(third)).await?.status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            login(&router, EMAIL, PASSWORD, None).await?.status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            login(&router, EMAIL, NEW_PASSWORD, None).await?.status(),
            StatusCode::OK
        );
        let version: i64 = sqlx::query_scalar("SELECT auth_version FROM users")
            .fetch_one(&pool)
            .await?;
        assert_eq!(version, 1);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn expired_idle_or_absolute_sessions_and_missing_versions_are_rejected() -> TestResult {
    with_test_database(|options| async move {
        let pool = PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        let router = app::router(pool.clone(), ORIGIN);
        register(&router).await?;
        let store = PostgresStore::new(pool.clone());

        let response = login(&router, EMAIL, PASSWORD, None).await?;
        let cookie = session_cookie(&response);
        let id = session_id(cookie);
        let renewed: time::OffsetDateTime = sqlx::query_scalar(
            "UPDATE tower_sessions.session SET expiry_date = now() + interval '12 hours' WHERE id = $1 RETURNING expiry_date",
        ).bind(id).fetch_one(&pool).await?;
        assert_eq!(me(&router, Some(cookie)).await?.status(), StatusCode::OK);
        let expiry: time::OffsetDateTime = sqlx::query_scalar(
            "SELECT expiry_date FROM tower_sessions.session WHERE id = $1",
        ).bind(id).fetch_one(&pool).await?;
        assert!(expiry >= renewed + time::Duration::hours(11));

        sqlx::query("UPDATE tower_sessions.session SET expiry_date = now() WHERE id = $1")
            .bind(id).execute(&pool).await?;
        assert_eq!(me(&router, Some(cookie)).await?.status(), StatusCode::UNAUTHORIZED);

        let response = login(&router, EMAIL, PASSWORD, None).await?;
        let cookie = session_cookie(&response);
        let id = session_id(cookie).parse()?;
        let mut record = store.load(&id).await?.expect("persisted session");
        // Backdate the original login while keeping the idle deadline fresh.
        let near_limit = time::OffsetDateTime::now_utc() - time::Duration::days(7)
            + time::Duration::hours(1);
        record.data.insert("issued_at".into(), json!(near_limit.unix_timestamp()));
        store.save(&record).await?;
        assert_eq!(me(&router, Some(cookie)).await?.status(), StatusCode::OK);
        let mut record = store.load(&id).await?.expect("renewed session");
        assert_eq!(record.data["issued_at"], near_limit.unix_timestamp());
        let limit = time::OffsetDateTime::now_utc() - time::Duration::days(7);
        record.data.insert("issued_at".into(), json!(limit.unix_timestamp()));
        store.save(&record).await?;
        assert_eq!(me(&router, Some(cookie)).await?.status(), StatusCode::UNAUTHORIZED);
        assert!(store.load(&id).await?.is_none());

        let response = login(&router, EMAIL, PASSWORD, None).await?;
        let cookie = session_cookie(&response);
        let id = session_id(cookie).parse()?;
        let mut record = store.load(&id).await?.expect("persisted session");
        assert!(record.data.remove("auth_version").is_some());
        store.save(&record).await?;
        assert_eq!(me(&router, Some(cookie)).await?.status(), StatusCode::UNAUTHORIZED);
        assert!(store.load(&id).await?.is_none());
        Ok(())
    }).await
}

#[tokio::test]
async fn logout_during_an_inflight_read_prevents_session_resurrection() -> TestResult {
    with_test_database(|options| async move {
        let pool = PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        let router = app::router(pool.clone(), ORIGIN);
        register(&router).await?;
        let session = login(&router, EMAIL, PASSWORD, None).await?;
        let cookie = session_cookie(&session);
        let mut blocker = pool.begin().await?;
        sqlx::query("LOCK TABLE users IN ACCESS EXCLUSIVE MODE")
            .execute(&mut *blocker)
            .await?;
        let read = me(&router, Some(cookie));
        let revoke = async {
            // Wait for the read to load its session and reach its account query.
            tokio::time::timeout(Duration::from_secs(3), wait_for_users_lock(&pool)).await??;
            assert_eq!(
                logout(&router, Some(cookie)).await?.status(),
                StatusCode::NO_CONTENT
            );
            blocker.rollback().await?;
            Ok::<_, TestError>(())
        };
        let (read, ()) = tokio::try_join!(read, revoke)?;
        assert!(matches!(
            read.status(),
            StatusCode::OK | StatusCode::UNAUTHORIZED
        ));
        assert_eq!(
            me(&router, Some(cookie)).await?.status(),
            StatusCode::UNAUTHORIZED
        );
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM tower_sessions.session WHERE id = $1")
                .bind(session_id(cookie))
                .fetch_one(&pool)
                .await?;
        assert_eq!(count, 0);
        Ok(())
    })
    .await
}

/// Poll until PostgreSQL confirms that a query is blocked on the users table.
async fn wait_for_users_lock(pool: &PgPool) -> Result<(), sqlx::Error> {
    loop {
        let waiting: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE relation = 'users'::regclass AND NOT granted)",
        ).fetch_one(pool).await?;
        if waiting {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn session_store_outage_fails_closed_and_recovers() -> TestResult {
    with_test_database(|options| async move {
        let pool = PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        let router = app::router(pool.clone(), ORIGIN);
        register(&router).await?;
        let session = login(&router, EMAIL, PASSWORD, None).await?;
        let cookie = session_cookie(&session);
        sqlx::query("ALTER TABLE tower_sessions.session RENAME TO offline_session")
            .execute(&pool)
            .await?;

        for response in [
            me(&router, Some(cookie)).await?,
            login(&router, EMAIL, PASSWORD, None).await?,
            logout(&router, Some(cookie)).await?,
        ] {
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            assert!(!response.headers().contains_key(header::SET_COOKIE));
            assert!(
                !body_json(response)
                    .await?
                    .to_string()
                    .contains("offline_session")
            );
        }

        sqlx::query("ALTER TABLE tower_sessions.offline_session RENAME TO session")
            .execute(&pool)
            .await?;
        assert_eq!(me(&router, Some(cookie)).await?.status(), StatusCode::OK);
        assert_eq!(
            logout(&router, Some(cookie)).await?.status(),
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            me(&router, Some(cookie)).await?.status(),
            StatusCode::UNAUTHORIZED
        );
        Ok(())
    })
    .await
}

#[tokio::test]
async fn each_auth_mutation_requires_a_trusted_origin_csrf_header_and_json() -> TestResult {
    with_test_database(|options| async move {
        let pool = PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        let router = app::router(pool, ORIGIN);

        for (method, path) in [
            (Method::POST, "/auth/login"),
            (Method::POST, "/auth/logout"),
            (Method::PUT, "/auth/password"),
        ] {
            for (origin, csrf, expected) in [
                (None, Some("1"), StatusCode::FORBIDDEN),
                (Some("null"), Some("1"), StatusCode::FORBIDDEN),
                (
                    Some("https://other.example.test"),
                    Some("1"),
                    StatusCode::FORBIDDEN,
                ),
                (Some(ORIGIN), None, StatusCode::FORBIDDEN),
                (Some(ORIGIN), Some("1"), StatusCode::UNSUPPORTED_MEDIA_TYPE),
            ] {
                let mut builder = Request::builder()
                    .method(method.clone())
                    .uri(path)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
                if let Some(origin) = origin {
                    builder = builder.header(header::ORIGIN, origin);
                }
                if let Some(csrf) = csrf {
                    builder = builder.header("x-csrf-protection", csrf);
                }
                let response = router
                    .clone()
                    .oneshot(builder.body(Body::from("password=secret"))?)
                    .await?;
                assert_eq!(
                    response.status(),
                    expected,
                    "{path} with origin {origin:?} and CSRF {csrf:?}"
                );
                assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
                assert!(!response.headers().contains_key(header::SET_COOKIE));
            }
        }
        Ok(())
    })
    .await
}

#[tokio::test]
async fn logout_rejects_streamed_payloads_before_revocation() -> TestResult {
    with_test_database(|options| async move {
        let pool = PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        let router = app::router(pool, ORIGIN);
        register(&router).await?;
        let logged_in = login(&router, EMAIL, PASSWORD, None).await?;
        let cookie = session_cookie(&logged_in);

        for (body, content_type, expected) in [
            (
                Body::from("{}"),
                Some("application/json"),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                Body::from("broken json"),
                Some("application/json"),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                Body::from("payload"),
                None,
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (Body::empty(), None, StatusCode::NO_CONTENT),
        ] {
            let mut builder = Request::post("/auth/logout")
                .header(header::ORIGIN, ORIGIN)
                .header("x-csrf-protection", "1")
                .header(header::COOKIE, cookie);
            if let Some(content_type) = content_type {
                builder = builder.header(header::CONTENT_TYPE, content_type);
            }
            let request = builder.body(Body::from_stream(body.into_data_stream()))?;
            let response = router.clone().oneshot(request).await?;
            assert_eq!(response.status(), expected);
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            if expected == StatusCode::NO_CONTENT {
                assert_cookie_removed(&response);
            } else {
                assert!(!response.headers().contains_key(header::SET_COOKIE));
                assert_eq!(me(&router, Some(cookie)).await?.status(), StatusCode::OK);
            }
        }
        assert_eq!(
            me(&router, Some(cookie)).await?.status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            logout(&router, Some(cookie)).await?.status(),
            StatusCode::NO_CONTENT
        );
        Ok(())
    })
    .await
}

#[tokio::test]
async fn password_commit_invalidates_previous_sessions_even_if_cleanup_fails() -> TestResult {
    with_test_database(|options| async move {
        let pool = PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        let router = app::router(pool.clone(), ORIGIN);
        register(&router).await?;
        let old = login(&router, EMAIL, PASSWORD, None).await?;
        let old_cookie = session_cookie(&old);
        sqlx::raw_sql(
            "CREATE FUNCTION fail_session_delete() RETURNS trigger
             LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'test session delete failure'; END; $$;
             CREATE TRIGGER fail_session_delete BEFORE DELETE ON tower_sessions.session
                 FOR EACH ROW EXECUTE FUNCTION fail_session_delete();",
        )
        .execute(&pool)
        .await?;

        let response = change_password(&router, old_cookie, PASSWORD, NEW_PASSWORD).await?;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert_cookie_removed(&response);
        let version: i64 = sqlx::query_scalar("SELECT auth_version FROM users")
            .fetch_one(&pool)
            .await?;
        assert_eq!(version, 1);
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM tower_sessions.session")
            .fetch_one(&pool)
            .await?;
        assert_eq!(count, 1);
        sqlx::query("DROP TRIGGER fail_session_delete ON tower_sessions.session")
            .execute(&pool)
            .await?;
        assert_eq!(
            me(&router, Some(old_cookie)).await?.status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            login(&router, EMAIL, NEW_PASSWORD, None).await?.status(),
            StatusCode::OK
        );
        Ok(())
    })
    .await
}

#[tokio::test]
async fn login_email_limit_normalizes_email_and_spans_peer_addresses() -> TestResult {
    with_test_database(|options| async move {
        let pool = PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        let router = app::router(pool, ORIGIN);
        for attempt in 0..=10 {
            let email = if attempt % 2 == 0 {
                " Reader@EXAMPLE.TEST "
            } else {
                EMAIL
            };
            let peer = SocketAddr::from(([192, 0, 2, attempt + 1], 12345));
            let response = login_from_peer(&router, email, peer).await?;
            if attempt < 10 {
                assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            } else {
                assert_rate_limited(&response)?;
            }
        }
        Ok(())
    })
    .await
}

/// Send a login attempt from the specified connection peer and an untrusted forwarded IP.
async fn login_from_peer(
    router: &Router,
    email: &str,
    peer: SocketAddr,
) -> Result<Response, TestError> {
    let request = Request::post("/auth/login")
        .header(header::ORIGIN, ORIGIN)
        .header("x-csrf-protection", "1")
        .header(header::CONTENT_TYPE, "application/json")
        .header(
            "x-forwarded-for",
            format!("203.0.113.{}", peer.port() % 100 + 1),
        )
        .header("x-real-ip", format!("203.0.113.{}", peer.port() % 100 + 1))
        .extension(ConnectInfo(peer))
        .body(Body::from(
            json!({"email": email, "password": PASSWORD}).to_string(),
        ))?;
    Ok(router.clone().oneshot(request).await?)
}

/// Require a safe rate-limit response and a positive retry delay in seconds.
fn assert_rate_limited(response: &Response) -> TestResult {
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    assert!(!response.headers().contains_key(header::SET_COOKIE));
    let seconds: u64 = response.headers()[header::RETRY_AFTER].to_str()?.parse()?;
    assert!((1..=60).contains(&seconds));
    Ok(())
}

#[tokio::test]
async fn peer_limit_ignores_forwarded_addresses_and_covers_registration() -> TestResult {
    with_test_database(|options| async move {
        let pool = PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        let router = app::router(pool, ORIGIN);
        for attempt in 0..30 {
            let peer = SocketAddr::from(([192, 0, 2, 1], 12345 + attempt));
            let email = format!("missing-{attempt}@example.test");
            let response = login_from_peer(&router, &email, peer).await?;
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        }
        let request = Request::post("/auth/register")
            .header(header::ORIGIN, ORIGIN)
            .header("x-csrf-protection", "1")
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-forwarded-for", "203.0.113.200")
            .header("x-real-ip", "203.0.113.200")
            .extension(ConnectInfo(SocketAddr::from(([192, 0, 2, 1], 12345))))
            .body(Body::from(
                json!({"email": EMAIL, "password": PASSWORD}).to_string(),
            ))?;
        let response = router.oneshot(request).await?;
        assert_rate_limited(&response)?;
        Ok(())
    })
    .await
}

#[tokio::test]
async fn users_list_applies_live_permissions_and_paginates_safe_fields() -> TestResult {
    with_test_database(|options| async move {
        let pool = PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        let router = app::router(pool.clone(), ORIGIN);
        register(&router).await?;

        let bearer_only = Request::get("/users")
            .header(header::AUTHORIZATION, "Bearer client-supplied-credential")
            .body(Body::empty())?;
        assert_eq!(router.clone().oneshot(bearer_only).await?.status(), StatusCode::UNAUTHORIZED);
        let login = login(&router, EMAIL, PASSWORD, None).await?;
        let cookie = session_cookie(&login);
        let response = request(&router, Method::GET, "/users", None, Some(cookie)).await?;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        sqlx::raw_sql(
            "INSERT INTO roles (id, name) VALUES ('00000000-0000-4000-8000-000000000003', 'Reader');
             INSERT INTO role_permissions SELECT roles.id, permissions.id FROM roles CROSS JOIN permissions
                 WHERE roles.name = 'Reader' AND permissions.name = 'users.read';
             INSERT INTO user_roles SELECT users.id, roles.id FROM users CROSS JOIN roles WHERE roles.name = 'Reader';
             INSERT INTO users (id, email, password_hash, created_at)
                 VALUES ('00000000-0000-4000-8000-000000000010', 'older@example.test', 'fixture-only', now() - interval '1 day');",
        ).execute(&pool).await?;
        for (page, email) in [(1, "older@example.test"), (2, EMAIL)] {
            let path = format!("/users?page={page}&per_page=1");
            let response = request(&router, Method::GET, &path, None, Some(cookie)).await?;
            assert_eq!(response.status(), StatusCode::OK);
            let result = body_json(response).await?;
            assert_eq!(result["page"], page);
            assert_eq!(result["per_page"], 1);
            assert_eq!(result["total"], 2);
            let items = result["items"].as_array().expect("items array");
            assert_eq!(items.len(), 1);
            assert_eq!(items[0]["email"], email);
            assert_eq!(items[0].as_object().expect("user object").len(), 5);
        }
        let response = request(&router, Method::GET, "/users?per_page=101", None, Some(cookie)).await?;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);

        sqlx::query("DELETE FROM role_permissions USING roles WHERE roles.id = role_permissions.role_id AND roles.name = 'Reader'")
            .execute(&pool).await?;
        let response = request(&router, Method::GET, "/users", None, Some(cookie)).await?;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(me(&router, Some(cookie)).await?.status(), StatusCode::OK);
        Ok(())
    }).await
}

#[tokio::test]
async fn simultaneous_password_changes_commit_only_one_version() -> TestResult {
    with_test_database(|options| async move {
        let pool = PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        let router = app::router(pool.clone(), ORIGIN);
        register(&router).await?;
        let first = login(&router, EMAIL, PASSWORD, None).await?;
        let second = login(&router, EMAIL, PASSWORD, None).await?;
        let mut blocker = pool.begin().await?;
        // Allow both requests to verify credentials before either can write.
        sqlx::query("LOCK TABLE users IN SHARE MODE")
            .execute(&mut *blocker)
            .await?;
        let release = async {
            tokio::time::timeout(Duration::from_secs(8), async {
                loop {
                    let count: i64 = sqlx::query_scalar(
                        "SELECT count(*) FROM pg_locks WHERE relation='users'::regclass
                         AND mode='RowExclusiveLock' AND NOT granted",
                    )
                    .fetch_one(&pool)
                    .await?;
                    if count == 2 {
                        break Ok::<_, sqlx::Error>(());
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await??;
            blocker.rollback().await?;
            Ok::<_, TestError>(())
        };
        let (a, b, ()) = tokio::try_join!(
            change_password(&router, session_cookie(&first), PASSWORD, NEW_PASSWORD),
            change_password(
                &router,
                session_cookie(&second),
                PASSWORD,
                "another password for racing"
            ),
            release
        )?;
        let mut statuses = [a.status(), b.status()];
        statuses.sort();
        assert_eq!(statuses, [StatusCode::NO_CONTENT, StatusCode::CONFLICT]);
        let version: i64 = sqlx::query_scalar("SELECT auth_version FROM users")
            .fetch_one(&pool)
            .await?;
        assert_eq!(version, 1);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn password_change_retries_a_confirmed_serialization_abort() -> TestResult {
    with_test_database(|options|async move{
        let pool=PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        let router=app::router(pool.clone(),ORIGIN);
        register(&router).await?;
        let session=login(&router,EMAIL,PASSWORD,None).await?;
        sqlx::raw_sql("CREATE SEQUENCE attempts;
            CREATE FUNCTION fail_once() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN
              IF nextval('attempts')=1 THEN RAISE serialization_failure; END IF;
              RETURN NEW;
            END $$;
            CREATE TRIGGER abort_first BEFORE UPDATE ON users FOR EACH ROW EXECUTE FUNCTION fail_once();")
            .execute(&pool).await?;
        let changed=change_password(&router,session_cookie(&session),PASSWORD,NEW_PASSWORD).await?;
        assert_eq!(changed.status(),StatusCode::NO_CONTENT);
        let counts:(i64,i64)=sqlx::query_as("SELECT auth_version,last_value FROM users CROSS JOIN attempts").fetch_one(&pool).await?;
        assert_eq!(counts,(1,2));
        Ok(())
    }).await
}

#[tokio::test]
async fn reactivation_does_not_restore_an_old_login() -> TestResult {
    with_test_database(|options| async move {
        let pool = PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        let router = app::router(pool.clone(), ORIGIN);
        register(&router).await?;
        let old = login(&router, EMAIL, PASSWORD, None).await?;
        let cookie = session_cookie(&old);
        sqlx::raw_sql(
            "UPDATE users SET is_active=false,auth_version=auth_version+1;
            UPDATE users SET is_active=true;",
        )
        .execute(&pool)
        .await?;
        assert_eq!(
            me(&router, Some(cookie)).await?.status(),
            StatusCode::UNAUTHORIZED
        );
        let new = login(&router, EMAIL, PASSWORD, None).await?;
        assert_eq!(
            me(&router, Some(session_cookie(&new))).await?.status(),
            StatusCode::OK
        );
        Ok(())
    })
    .await
}
