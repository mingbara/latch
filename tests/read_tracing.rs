//! PostgreSQL integration tests for request-correlated, sanitized read diagnostics.

mod common;

use std::{
    io,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
    response::Response,
};
use common::{TestResult, with_test_database};
use latch::{app, database, roles::ADMIN_ROLE_ID};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;
use tracing::instrument::WithSubscriber;
use uuid::Uuid;

/// Error type shared by HTTP and database fixture helpers.
type TestError = Box<dyn std::error::Error + Send + Sync>;

/// Origin accepted by the test router for browser mutations.
const ORIGIN: &str = "https://latch.example.test";
/// Disposable email whose presence in traces would disclose a SQL bind value.
const EMAIL: &str = "trace-reader@example.test";
/// Disposable password used to establish a real session.
const PASSWORD: &str = "trace-only-password-example";
/// Bearer token that must never be recorded in traces.
const BEARER_TOKEN: &str = "trace-only-client-credential";
/// Query parameters that must not appear as part of a logged raw URI.
const USERS_PAGE: &str = "/users?page=1&per_page=1";

/// Writable in-memory destination shared by a scoped tracing subscriber and its test.
#[derive(Clone, Default)]
struct TraceLog(
    /// Formatted events emitted while polling the tested HTTP requests.
    Arc<Mutex<Vec<u8>>>,
);

/// Let the subscriber create independent writers backed by the same buffer.
impl io::Write for TraceLog {
    /// Append formatted tracing output.
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().expect("trace log lock").write(bytes)
    }

    /// Complete a flush because the log is already in memory.
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl TraceLog {
    /// Run a request with a task-scoped subscriber and preserve its request span.
    async fn send(&self, router: &Router, request: Request<Body>) -> Result<Response, TestError> {
        let log = self.clone();
        let subscriber = tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || log.clone())
            .finish();
        Ok(router
            .clone()
            .oneshot(request)
            .with_subscriber(subscriber)
            .await?)
    }

    /// Copy all captured tracing output for assertions.
    fn contents(&self) -> String {
        String::from_utf8(self.0.lock().expect("trace log lock").clone())
            .expect("tracing output is UTF-8")
    }
}

/// Build a browser mutation carrying disposable credentials.
fn credentials_request(path: &str) -> Result<Request<Body>, TestError> {
    Ok(Request::post(path)
        .header(header::ORIGIN, ORIGIN)
        .header("x-csrf-protection", "1")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"email": EMAIL, "password": PASSWORD}).to_string(),
        ))?)
}

/// Build a role creation request for the management trace checks.
fn create_role_request(cookie: &str) -> Result<Request<Body>, TestError> {
    Ok(Request::post("/roles")
        .header(header::ORIGIN, ORIGIN)
        .header("x-csrf-protection", "1")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::COOKIE, cookie)
        .body(Body::from(json!({"name": "Trace Reader"}).to_string()))?)
}

/// Read the generated request identifier echoed by the server.
fn request_id(response: &Response) -> Result<Uuid, TestError> {
    Ok(Uuid::parse_str(
        response.headers()["x-request-id"].to_str()?,
    )?)
}

/// Find the operation event in the response's request span.
fn event<'a>(log: &'a str, request_id: Uuid, operation: &str) -> &'a str {
    let id = format!("request_id={request_id}");
    let unquoted = format!("operation={operation}");
    let quoted = format!("operation=\"{operation}\"");
    let mut events = log.lines().filter(|line| {
        line.contains(&id)
            && line
                .split_ascii_whitespace()
                .any(|field| field == unquoted || field == quoted)
    });
    let event = events.next().expect("request-correlated operation event");
    assert!(events.next().is_none(), "expected one operation event");
    event
}

/// Read a numeric timing field from a captured database event.
fn timing(event: &str, field: &str) -> f64 {
    event
        .split_ascii_whitespace()
        .filter_map(|part| part.split_once('='))
        .find_map(|(name, value)| (name == field).then_some(value))
        .expect("database event timing field")
        .parse()
        .expect("database event timing is numeric")
}

/// Check that the database tracing fields report the expected outcome.
fn assert_read(event: &str, level: &str, outcome: &str, error_code: &str) {
    assert_eq!(event.split_ascii_whitespace().next(), Some(level));
    assert!(event.contains("latch::database::read"));
    for (field, expected) in [("outcome", outcome), ("error_code", error_code)] {
        assert!(
            event.split_ascii_whitespace().any(|part| {
                part.split_once('=').is_some_and(|(name, value)| {
                    name == field && value.trim_matches('"') == expected
                })
            }),
            "database event must record {field}={expected}",
        );
    }
    for field in ["pool_wait_ms", "query_ms"] {
        let milliseconds = timing(event, field);
        assert!(milliseconds.is_finite() && milliseconds >= 0.0);
    }
}

/// Check the total elapsed time and safe outcome of a tower-sessions operation.
fn assert_session(event: &str, level: &str, outcome: &str, error_code: &str) {
    assert_eq!(event.split_ascii_whitespace().next(), Some(level));
    assert!(event.contains("latch::auth::session"));
    assert!(event.contains(&format!("outcome=\"{outcome}\"")));
    assert!(event.contains(&format!("error_code=\"{error_code}\"")));
    let duration = timing(event, "duration_ms");
    assert!(duration.is_finite() && duration >= 0.0);
}

/// Assert that a database failure preserves the public HTTP error contract.
async fn assert_unavailable(response: Response) -> Result<Uuid, TestError> {
    let id = request_id(&response)?;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(!response.headers().contains_key(header::SET_COOKIE));
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let body: Value = serde_json::from_slice(&to_bytes(response.into_body(), 1024).await?)?;
    assert_eq!(
        body,
        json!({"error": {"code": "database_unavailable", "message": "Database unavailable"}})
    );
    Ok(id)
}

/// Reject sensitive fixture values and raw SQL diagnostics anywhere in the logs.
fn assert_redacted(log: &str, values: &[&str]) {
    for value in values.iter().copied().chain([
        EMAIL,
        PASSWORD,
        BEARER_TOKEN,
        USERS_PAGE,
        "$argon2id$",
        "postgres://",
        "postgresql://",
        "statement timeout",
        "SELECT ",
    ]) {
        assert!(
            !log.contains(value),
            "trace disclosed sensitive or raw diagnostic data"
        );
    }
}

#[tokio::test]
async fn response_request_id_links_read_and_management_timings() -> TestResult {
    with_test_database(|options| async move {
        let database_name = options.get_database().expect("fixture database").to_owned();
        let pool = PgPoolOptions::new()
            .connect_with(options.options([("lock_timeout", "250ms")]))
            .await?;
        database::initialize(&pool).await?;
        let router = app::router(pool.clone(), ORIGIN);
        let log = TraceLog::default();

        let registered = log
            .send(&router, credentials_request("/auth/register")?)
            .await?;
        assert_eq!(registered.status(), StatusCode::CREATED);
        let body: Value = serde_json::from_slice(&to_bytes(registered.into_body(), 1024).await?)?;
        let user_id: Uuid = serde_json::from_value(body["id"].clone())?;
        sqlx::query("INSERT INTO user_roles (user_id, role_id) VALUES ($1, $2)")
            .bind(user_id)
            .bind(ADMIN_ROLE_ID)
            .execute(&pool)
            .await?;

        let login = log
            .send(&router, credentials_request("/auth/login")?)
            .await?;
        assert_eq!(login.status(), StatusCode::OK);
        let login_id = request_id(&login)?;
        let cookie = login.headers()[header::SET_COOKIE]
            .to_str()?
            .split(';')
            .next()
            .expect("login cookie pair");
        let (_, session_id) = cookie.split_once('=').expect("session cookie value");

        let response = log
            .send(
                &router,
                Request::get(USERS_PAGE)
                    .header(header::COOKIE, cookie)
                    .header(header::AUTHORIZATION, format!("Bearer {BEARER_TOKEN}"))
                    .body(Body::empty())?,
            )
            .await?;
        assert_eq!(response.status(), StatusCode::OK);
        let id = request_id(&response)?;
        let mut blocker = pool.begin().await?;
        sqlx::query("SELECT id FROM roles WHERE id = $1 FOR UPDATE")
            .bind(ADMIN_ROLE_ID)
            .fetch_one(&mut *blocker)
            .await?;
        let blocked = tokio::time::timeout(
            Duration::from_secs(5),
            log.send(&router, create_role_request(cookie)?),
        )
        .await??;
        let lock_timeout_id = assert_unavailable(blocked).await?;
        blocker.rollback().await?;
        let created = log.send(&router, create_role_request(cookie)?).await?;
        assert_eq!(created.status(), StatusCode::CREATED);
        let created_id = request_id(&created)?;
        let logout = log
            .send(
                &router,
                Request::post("/auth/logout")
                    .header(header::ORIGIN, ORIGIN)
                    .header("x-csrf-protection", "1")
                    .header(header::COOKIE, cookie)
                    .body(Body::empty())?,
            )
            .await?;
        assert_eq!(logout.status(), StatusCode::NO_CONTENT);
        let logout_id = request_id(&logout)?;
        let trace = log.contents();
        for (request_id, operation) in [
            (login_id, "session.create"),
            (id, "session.load"),
            (logout_id, "session.delete"),
        ] {
            assert_session(
                event(&trace, request_id, operation),
                "INFO",
                "success",
                "none",
            );
        }
        assert_read(
            event(&trace, id, "session.renew"),
            "INFO",
            "success",
            "none",
        );
        let authorized = event(&trace, id, "authorize");
        assert!(authorized.contains("permission=\"users.read\""));
        assert!(authorized.contains("allowed=true"));
        assert_read(
            event(&trace, id, "permissions.allows"),
            "INFO",
            "success",
            "none",
        );
        assert_read(event(&trace, id, "users.page"), "INFO", "success", "none");
        assert!(event(&trace, id, "http_request").contains("status=200"));
        for id in [lock_timeout_id, created_id] {
            for operation in ["database.write_acquire", "database.write_begin"] {
                let phase = event(&trace, id, operation);
                assert!(phase.contains("outcome=\"success\""));
                let duration = timing(phase, "duration_ms");
                assert!(duration.is_finite() && duration >= 0.0);
            }
        }
        let blocked_lock = event(&trace, lock_timeout_id, "database.admin_lock");
        assert!(blocked_lock.contains("outcome=\"error\""));
        assert!(timing(blocked_lock, "lock_wait_ms") > 0.0);
        let failure = event(&trace, lock_timeout_id, "database.write_step");
        assert!(failure.contains("phase=\"statement\""));
        assert!(failure.contains("error_code=\"lock_timeout\""));
        let acquired_lock = event(&trace, created_id, "database.admin_lock");
        assert!(acquired_lock.contains("outcome=\"success\""));
        let lock_wait = timing(acquired_lock, "lock_wait_ms");
        assert!(lock_wait.is_finite() && lock_wait >= 0.0);
        assert_redacted(&trace, &[cookie, session_id, &database_name]);

        Ok(())
    })
    .await
}

#[tokio::test]
async fn business_read_distinguishes_pool_and_statement_timeouts_and_recovers() -> TestResult {
    with_test_database(|options| async move {
        let database_name = options.get_database().expect("fixture database").to_owned();
        let fixture_pool = PgPoolOptions::new().connect_with(options.clone()).await?;
        database::initialize(&fixture_pool).await?;
        let pool = PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_millis(500))
            .connect_with(options.options([("statement_timeout", "250ms")]))
            .await?;
        let router = app::router(pool.clone(), ORIGIN);
        let log = TraceLog::default();
        let registered = log
            .send(&router, credentials_request("/auth/register")?)
            .await?;
        assert_eq!(registered.status(), StatusCode::CREATED);

        let held_connection = pool.acquire().await?;
        let exhausted = tokio::time::timeout(
            Duration::from_secs(5),
            log.send(&router, credentials_request("/auth/login")?),
        )
        .await??;
        let pool_timeout_id = assert_unavailable(exhausted).await?;
        drop(held_connection);

        let recovered = log
            .send(&router, credentials_request("/auth/login")?)
            .await?;
        assert_eq!(recovered.status(), StatusCode::OK);
        let recovered_id = request_id(&recovered)?;

        // A second pool holds the table lock while the router still has a connection.
        let mut blocker = fixture_pool.begin().await?;
        sqlx::query("LOCK TABLE users IN ACCESS EXCLUSIVE MODE")
            .execute(&mut *blocker)
            .await?;
        let canceled = tokio::time::timeout(
            Duration::from_secs(5),
            log.send(&router, credentials_request("/auth/login")?),
        )
        .await??;
        let statement_timeout_id = assert_unavailable(canceled).await?;
        blocker.rollback().await?;

        let recovered_again = log
            .send(&router, credentials_request("/auth/login")?)
            .await?;
        assert_eq!(recovered_again.status(), StatusCode::OK);
        let recovered_again_id = request_id(&recovered_again)?;
        let cookie = recovered_again.headers()[header::SET_COOKIE]
            .to_str()?
            .split(';')
            .next()
            .expect("login cookie pair");
        let (_, session_id) = cookie.split_once('=').expect("session cookie value");

        let mut blocker = fixture_pool.begin().await?;
        sqlx::query("LOCK TABLE tower_sessions.session IN ACCESS EXCLUSIVE MODE")
            .execute(&mut *blocker)
            .await?;
        let unavailable = log
            .send(
                &router,
                Request::get("/auth/me")
                    .header(header::COOKIE, cookie)
                    .body(Body::empty())?,
            )
            .await?;
        let store_backend_id = assert_unavailable(unavailable).await?;
        blocker.rollback().await?;

        sqlx::query("UPDATE tower_sessions.session SET data = ''::bytea WHERE id = $1")
            .bind(session_id)
            .execute(&fixture_pool)
            .await?;
        let invalid = log
            .send(
                &router,
                Request::get("/auth/me")
                    .header(header::COOKIE, cookie)
                    .body(Body::empty())?,
            )
            .await?;
        let store_decode_id = assert_unavailable(invalid).await?;
        let trace = log.contents();
        assert_session(
            event(&trace, store_backend_id, "session.load"),
            "WARN",
            "error",
            "store_backend",
        );
        assert_session(
            event(&trace, store_decode_id, "session.load"),
            "WARN",
            "error",
            "decode",
        );

        let exhausted = event(&trace, pool_timeout_id, "users.credentials");
        assert_read(exhausted, "WARN", "error", "pool_timeout");
        assert!(timing(exhausted, "pool_wait_ms") > 0.0);
        assert_eq!(timing(exhausted, "query_ms"), 0.0);
        let canceled = event(&trace, statement_timeout_id, "users.credentials");
        assert_read(canceled, "WARN", "error", "query_canceled");
        assert!(timing(canceled, "query_ms") > 0.0);
        for id in [recovered_id, recovered_again_id] {
            assert_read(
                event(&trace, id, "users.credentials"),
                "INFO",
                "success",
                "none",
            );
        }
        assert_redacted(&trace, &[cookie, session_id, &database_name]);

        Ok(())
    })
    .await
}
