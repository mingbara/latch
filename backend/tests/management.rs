//! HTTP and PostgreSQL contracts for administrative writes.

mod common;

use std::time::Duration;

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
    response::Response,
};
use common::{TestResult, with_test_database};
use latch::{
    app, database,
    roles::{ADMIN_ROLE_ID, USER_ROLE_ID},
};
use serde_json::{Value, json};
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use tower::ServiceExt;
use uuid::Uuid;

/// Error type shared by the HTTP and database fixtures.
type TestError = Box<dyn std::error::Error + Send + Sync>;

/// Origin trusted by the fixture router.
const ORIGIN: &str = "https://latch.example.test";

/// Disposable account password.
const PASSWORD: &str = "management-test-password";

/// Application and database handles for one disposable database.
struct Fixture {
    /// HTTP entry point with normal middleware.
    router: Router,
    /// Pool for fixture setup and persisted-state assertions.
    pool: PgPool,
}

/// Build and exercise the management API in an isolated database.
impl Fixture {
    /// Initialize the business and session schemas.
    async fn new(options: PgConnectOptions) -> Result<Self, TestError> {
        let pool = PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        let router = app::router(pool.clone(), ORIGIN);
        Ok(Self { router, pool })
    }

    /// Register and log in through the public HTTP routes.
    async fn account(&self, email: &str) -> Result<(Uuid, String), TestError> {
        let account = self
            .expect(
                Method::POST,
                "/auth/register",
                None,
                Some(json!({"email":email,"password":PASSWORD})),
                StatusCode::CREATED,
            )
            .await?;
        let id = serde_json::from_value(account["id"].clone())?;
        Ok((id, self.login(email).await?))
    }

    /// Obtain one independent browser cookie.
    async fn login(&self, email: &str) -> Result<String, TestError> {
        let response = self
            .send(
                Method::POST,
                "/auth/login",
                None,
                Some(json!({"email":email,"password":PASSWORD})),
            )
            .await?;
        assert_eq!(response.status(), StatusCode::OK, "login status");
        let cookie = response.headers()[header::SET_COOKIE]
            .to_str()?
            .split(';')
            .next()
            .expect("session cookie pair");
        Ok(cookie.to_owned())
    }

    /// Register an account and seed its administrator assignment.
    async fn admin(&self) -> Result<(Uuid, String), TestError> {
        let (id, cookie) = self.account("admin@example.test").await?;
        sqlx::query("INSERT INTO user_roles (user_id, role_id) VALUES ($1, $2)")
            .bind(id)
            .bind(ADMIN_ROLE_ID)
            .execute(&self.pool)
            .await?;
        Ok((id, cookie))
    }

    /// Send a request with the trusted origin and optional identity and JSON.
    async fn send(
        &self,
        method: Method,
        path: &str,
        cookie: Option<&str>,
        body: Option<Value>,
    ) -> Result<Response, TestError> {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::ORIGIN, ORIGIN)
            .header("x-csrf-protection", "1");
        if let Some(cookie) = cookie {
            request = request.header(header::COOKIE, cookie);
        }
        let body = match body {
            Some(body) => {
                request = request.header(header::CONTENT_TYPE, "application/json");
                Body::from(body.to_string())
            }
            None => Body::empty(),
        };
        Ok(self.router.clone().oneshot(request.body(body)?).await?)
    }

    /// Verify the expected status and response shape, including empty 204 responses.
    async fn expect(
        &self,
        method: Method,
        path: &str,
        cookie: Option<&str>,
        body: Option<Value>,
        status: StatusCode,
    ) -> Result<Value, TestError> {
        let response = self.send(method.clone(), path, cookie, body).await?;
        let actual = response.status();
        let bytes = to_bytes(response.into_body(), 64 * 1024).await?;
        assert_eq!(
            actual,
            status,
            "{method} {path}: {}",
            String::from_utf8_lossy(&bytes)
        );
        if status == StatusCode::NO_CONTENT {
            assert!(bytes.is_empty(), "{method} {path} returned a body");
            return Ok(Value::Null);
        }
        let value: Value = serde_json::from_slice(&bytes)?;
        if status.is_client_error() || status.is_server_error() {
            assert!(
                value["error"]["code"].is_string(),
                "{method} {path}: {value}"
            );
            assert!(
                value["error"]["message"].is_string(),
                "{method} {path}: {value}"
            );
        }
        Ok(value)
    }

    /// Fetch JSON using the specified identity and expected status.
    async fn get(
        &self,
        path: &str,
        cookie: Option<&str>,
        status: StatusCode,
    ) -> Result<Value, TestError> {
        self.expect(Method::GET, path, cookie, None, status).await
    }

    /// Submit a status change and verify the requested response status.
    async fn set_status(
        &self,
        path: &str,
        admin: &str,
        is_active: bool,
        status: StatusCode,
    ) -> Result<Value, TestError> {
        self.expect(
            Method::PATCH,
            path,
            Some(admin),
            Some(json!({"is_active":is_active})),
            status,
        )
        .await
    }

    /// Replace one ID collection and require an empty success response.
    async fn replace_set(&self, path: &str, admin: &str, field: &str, ids: &[Uuid]) -> TestResult {
        self.expect(
            Method::PUT,
            path,
            Some(admin),
            Some(json!({field:ids})),
            StatusCode::NO_CONTENT,
        )
        .await?;
        Ok(())
    }

    /// Create a custom role through the management endpoint.
    async fn role(&self, admin: &str, name: &str) -> Result<Uuid, TestError> {
        let role = self
            .expect(
                Method::POST,
                "/roles",
                Some(admin),
                Some(json!({"name":name})),
                StatusCode::CREATED,
            )
            .await?;
        let id = serde_json::from_value(role["id"].clone())?;
        assert_eq!(
            role,
            json!({"id":id, "name":name.trim(), "description":null, "is_builtin":false})
        );
        Ok(id)
    }

    /// Resolve a permission UUID from the public catalog.
    async fn permission(&self, admin: &str, name: &str) -> Result<Uuid, TestError> {
        let catalog = self
            .get("/permissions", Some(admin), StatusCode::OK)
            .await?;
        let permission = catalog
            .as_array()
            .expect("catalog array")
            .iter()
            .find(|entry| entry["name"] == name)
            .expect("seeded permission in catalog");
        Ok(serde_json::from_value(permission["id"].clone())?)
    }

    /// Read assigned roles in UUID order.
    async fn user_roles(&self, user: Uuid) -> Result<Vec<Uuid>, TestError> {
        Ok(
            sqlx::query_scalar(
                "SELECT role_id FROM user_roles WHERE user_id = $1 ORDER BY role_id",
            )
            .bind(user)
            .fetch_all(&self.pool)
            .await?,
        )
    }

    /// Read a role's persisted grants in UUID order.
    async fn grants(&self, role: Uuid) -> Result<Vec<Uuid>, TestError> {
        Ok(sqlx::query_scalar(
            "SELECT permission_id FROM role_permissions WHERE role_id = $1 ORDER BY permission_id",
        )
        .bind(role)
        .fetch_all(&self.pool)
        .await?)
    }

    /// Read the status and session version stored for an account.
    async fn status_version(&self, user: Uuid) -> Result<(bool, i64), TestError> {
        Ok(
            sqlx::query_as("SELECT is_active, auth_version FROM users WHERE id = $1")
                .bind(user)
                .fetch_one(&self.pool)
                .await?,
        )
    }
}

#[tokio::test]
async fn management_routes_grant_and_revoke_live_permissions() -> TestResult {
    with_test_database(|options| async move {
        let fixture = Fixture::new(options).await?;
        let (_, admin) = fixture.admin().await?;
        let (reader, cookie) = fixture.account("reader@example.test").await?;
        let reader_roles = format!("/users/{reader}/roles");
        let reader_role = fixture.role(&admin, "  Reader  ").await?;
        let backup_role = fixture.role(&admin, "Backup").await?;
        let users_read = fixture.permission(&admin, "users.read").await?;
        fixture.expect(Method::GET, "/users", Some(&cookie), None, StatusCode::FORBIDDEN).await?;
        for role in [reader_role, backup_role] {
            fixture.replace_set(&format!("/roles/{role}/permissions"), &admin, "permission_ids", &[users_read, users_read]).await?;
            assert_eq!(fixture.grants(role).await?, [users_read]);
        }
        fixture
            .replace_set(&reader_roles, &admin, "role_ids", &[reader_role])
            .await?;
        fixture
            .get("/users", Some(&cookie), StatusCode::OK)
            .await?;
        for _ in 0..2 {
            fixture.replace_set(&reader_roles, &admin, "role_ids", &[reader_role, backup_role, reader_role, USER_ROLE_ID]).await?;
        }
        let mut expected_roles = vec![USER_ROLE_ID, reader_role, backup_role];
        expected_roles.sort_unstable();
        assert_eq!(fixture.user_roles(reader).await?, expected_roles);
        fixture.expect(Method::GET, "/users", Some(&cookie), None, StatusCode::OK).await?;

        fixture.replace_set(&reader_roles, &admin, "role_ids", &[backup_role]).await?;
        fixture.expect(Method::GET, "/users", Some(&cookie), None, StatusCode::OK).await?;
        fixture.replace_set(&format!("/roles/{backup_role}/permissions"), &admin, "permission_ids", &[]).await?;
        fixture.expect(Method::GET, "/users", Some(&cookie), None, StatusCode::FORBIDDEN).await?;
        let me = fixture.expect(Method::GET, "/auth/me", Some(&cookie), None, StatusCode::OK).await?;
        assert_eq!(me["roles"], json!(["Backup","User"]));
        assert_eq!(me["permissions"], json!([]));
        assert_eq!(fixture.status_version(reader).await?, (true, 0));

        let role_path = format!("/roles/{reader_role}");
        let updated = fixture.expect(
            Method::PATCH, &role_path, Some(&admin), Some(json!({"name":"  Reviewer  ","description":"Reviews accounts"})),
            StatusCode::OK,
        ).await?;
        assert_eq!(updated, json!({"id":reader_role,"name":"Reviewer","description":"Reviews accounts","is_builtin":false}));
        let updated = fixture.expect(
            Method::PATCH, &role_path, Some(&admin), Some(json!({"description":null})), StatusCode::OK,
        ).await?;
        assert_eq!(updated["name"], "Reviewer");
        assert!(updated["description"].is_null(), "{updated}");
        fixture.expect(Method::DELETE, &role_path, Some(&admin), None, StatusCode::NO_CONTENT).await?;
        assert!(fixture.grants(reader_role).await?.is_empty(), "role grants must cascade");
        fixture.expect(Method::GET, &role_path, Some(&admin), None, StatusCode::NOT_FOUND).await?;
        fixture.expect(
            Method::DELETE, &format!("/roles/{backup_role}"), Some(&admin), None, StatusCode::CONFLICT,
        ).await?;
        fixture.replace_set(&reader_roles, &admin, "role_ids", &[]).await?;
        assert_eq!(fixture.user_roles(reader).await?, [USER_ROLE_ID]);
        Ok(())
    }).await
}

#[tokio::test]
async fn account_status_changes_revoke_every_old_session_once() -> TestResult {
    with_test_database(|options| async move {
        let fixture = Fixture::new(options).await?;
        let (admin_id, admin) = fixture.admin().await?;
        let email = "member@example.test";
        let (member, first) = fixture.account(email).await?;
        let second = fixture.login(email).await?;
        let path = format!("/users/{member}");
        for _ in 0..2 {
            let account = fixture
                .set_status(&path, &admin, false, StatusCode::OK)
                .await?;
            assert_eq!(
                account,
                json!({
                    "id":member,"email":email,"is_active":false,
                    "created_at":account["created_at"],"updated_at":account["updated_at"],
                })
            );
            assert_eq!(fixture.status_version(member).await?, (false, 1));
        }
        fixture
            .get("/auth/me", Some(&first), StatusCode::UNAUTHORIZED)
            .await?;
        fixture
            .set_status(&path, &admin, true, StatusCode::OK)
            .await?;
        assert_eq!(fixture.status_version(member).await?, (true, 1));
        for cookie in [&first, &second] {
            fixture
                .get("/auth/me", Some(cookie), StatusCode::UNAUTHORIZED)
                .await?;
        }
        let renewed = fixture.login(email).await?;
        fixture
            .get("/auth/me", Some(&renewed), StatusCode::OK)
            .await?;

        fixture
            .set_status(
                &format!("/users/{admin_id}"),
                &admin,
                false,
                StatusCode::CONFLICT,
            )
            .await?;
        fixture
            .expect(
                Method::PUT,
                &format!("/users/{admin_id}/roles"),
                Some(&admin),
                Some(json!({"role_ids":[]})),
                StatusCode::CONFLICT,
            )
            .await?;
        assert_eq!(fixture.status_version(admin_id).await?, (true, 0));
        assert_eq!(
            fixture.user_roles(admin_id).await?,
            [USER_ROLE_ID, ADMIN_ROLE_ID]
        );
        Ok(())
    })
    .await
}

#[tokio::test]
async fn every_write_requires_admin_membership_and_its_specific_permission() -> TestResult {
    with_test_database(|options| async move {
        let fixture = Fixture::new(options).await?;
        let (_, admin) = fixture.admin().await?;
        let (member, cookie) = fixture.account("member@example.test").await?;
        let role = fixture.role(&admin, "Custom").await?;
        let writes = [
            (
                Method::PATCH,
                format!("/users/{member}"),
                Some(json!({"is_active":false})),
                "users.update",
            ),
            (
                Method::PUT,
                format!("/users/{member}/roles"),
                Some(json!({"role_ids":[ADMIN_ROLE_ID]})),
                "users.assign_roles",
            ),
            (
                Method::POST,
                "/roles".to_owned(),
                Some(json!({"name":"Unauthorized"})),
                "roles.create",
            ),
            (
                Method::PATCH,
                format!("/roles/{role}"),
                Some(json!({"name":"Unauthorized"})),
                "roles.update",
            ),
            (
                Method::DELETE,
                format!("/roles/{role}"),
                None,
                "roles.delete",
            ),
            (
                Method::PUT,
                format!("/roles/{role}/permissions"),
                Some(json!({"permission_ids":[]})),
                "roles.update",
            ),
        ];
        for (method, path, body, _) in &writes {
            fixture
                .expect(
                    method.clone(),
                    path,
                    None,
                    body.clone(),
                    StatusCode::UNAUTHORIZED,
                )
                .await?;
            fixture
                .expect(
                    method.clone(),
                    path,
                    Some(&cookie),
                    body.clone(),
                    StatusCode::FORBIDDEN,
                )
                .await?;
        }

        // Seed a state the public API forbids, with all write codes on a custom role.
        sqlx::query(
            "INSERT INTO role_permissions (role_id, permission_id)
             SELECT $1, id FROM permissions WHERE name = ANY($2)",
        )
        .bind(role)
        .bind([
            "users.update",
            "users.assign_roles",
            "roles.create",
            "roles.update",
            "roles.delete",
        ])
        .execute(&fixture.pool)
        .await?;
        sqlx::query("INSERT INTO user_roles (user_id, role_id) VALUES ($1, $2)")
            .bind(member)
            .bind(role)
            .execute(&fixture.pool)
            .await?;
        for (method, path, body, permission) in writes {
            fixture
                .expect(
                    method.clone(),
                    &path,
                    Some(&cookie),
                    body.clone(),
                    StatusCode::FORBIDDEN,
                )
                .await?;
            sqlx::query(
                "DELETE FROM role_permissions WHERE role_id = $1
                 AND permission_id = (SELECT id FROM permissions WHERE name = $2)",
            )
            .bind(ADMIN_ROLE_ID)
            .bind(permission)
            .execute(&fixture.pool)
            .await?;
            fixture
                .expect(method, &path, Some(&admin), body, StatusCode::FORBIDDEN)
                .await?;
            sqlx::query(
                "INSERT INTO role_permissions (role_id, permission_id)
                 SELECT $1, id FROM permissions WHERE name = $2",
            )
            .bind(ADMIN_ROLE_ID)
            .bind(permission)
            .execute(&fixture.pool)
            .await?;
        }
        assert_eq!(fixture.status_version(member).await?, (true, 0));
        let mut expected = [USER_ROLE_ID, role];
        expected.sort_unstable();
        assert_eq!(fixture.user_roles(member).await?, expected);
        assert_eq!(fixture.grants(role).await?.len(), 5);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn rejected_management_requests_preserve_existing_rows_and_relationships() -> TestResult {
    with_test_database(|options| async move {
        let fixture = Fixture::new(options).await?;
        let (_, admin) = fixture.admin().await?;
        let (member, _) = fixture.account("member@example.test").await?;
        let role = fixture.role(&admin, "Reader").await?;
        let users_read = fixture.permission(&admin, "users.read").await?;
        let users_update = fixture.permission(&admin, "users.update").await?;
        let roles_read = fixture.permission(&admin, "roles.read").await?;
        let role_path = format!("/roles/{role}");
        let grants_path = format!("{role_path}/permissions");
        let user_roles_path = format!("/users/{member}/roles");
        fixture
            .replace_set(&grants_path, &admin, "permission_ids", &[users_read])
            .await?;
        fixture
            .replace_set(&user_roles_path, &admin, "role_ids", &[role])
            .await?;
        let original_roles = fixture.user_roles(member).await?;

        for (method, path, body, status) in [
            (
                Method::POST,
                "/roles".to_owned(),
                Some(json!({"name":"rEAdEr"})),
                StatusCode::CONFLICT,
            ),
            (
                Method::POST,
                "/roles".to_owned(),
                Some(json!({"name":"   "})),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                Method::POST,
                "/roles".to_owned(),
                Some(json!({"name":"a".repeat(65)})),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                Method::POST,
                "/roles".to_owned(),
                Some(json!({"name":"Valid","description":"a".repeat(501)})),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                Method::PATCH,
                role_path.clone(),
                Some(json!({})),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                Method::PATCH,
                role_path.clone(),
                Some(json!({"name":null})),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                Method::PATCH,
                role_path.clone(),
                Some(json!({"name":"Valid","is_builtin":true})),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                Method::PATCH,
                format!("/roles/{}", Uuid::nil()),
                Some(json!({"name":"Valid"})),
                StatusCode::NOT_FOUND,
            ),
            (
                Method::DELETE,
                format!("/roles/{}", Uuid::nil()),
                None,
                StatusCode::NOT_FOUND,
            ),
            (
                Method::DELETE,
                role_path.clone(),
                Some(json!({})),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                Method::PUT,
                format!("/roles/{}/permissions", Uuid::nil()),
                Some(json!({"permission_ids":[]})),
                StatusCode::NOT_FOUND,
            ),
            (
                Method::PATCH,
                format!("/users/{}", Uuid::nil()),
                Some(json!({"is_active":false})),
                StatusCode::NOT_FOUND,
            ),
            (
                Method::PUT,
                format!("/users/{}/roles", Uuid::nil()),
                Some(json!({"role_ids":[]})),
                StatusCode::NOT_FOUND,
            ),
            (
                Method::PUT,
                grants_path.clone(),
                Some(json!({"permission_ids":[roles_read,Uuid::nil()]})),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                Method::PUT,
                grants_path.clone(),
                Some(json!({"permission_ids":[roles_read,users_update]})),
                StatusCode::FORBIDDEN,
            ),
            (
                Method::PUT,
                user_roles_path.clone(),
                Some(json!({"role_ids":[ADMIN_ROLE_ID,Uuid::nil()]})),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
        ] {
            fixture
                .expect(method, &path, Some(&admin), body, status)
                .await?;
        }
        for protected in [USER_ROLE_ID, ADMIN_ROLE_ID] {
            let path = format!("/roles/{protected}");
            for (method, path, body) in [
                (Method::PATCH, path.clone(), Some(json!({"name":"Changed"}))),
                (Method::DELETE, path.clone(), None),
                (
                    Method::PUT,
                    format!("{path}/permissions"),
                    Some(json!({"permission_ids":[]})),
                ),
            ] {
                fixture
                    .expect(method, &path, Some(&admin), body, StatusCode::FORBIDDEN)
                    .await?;
            }
        }
        assert_eq!(fixture.user_roles(member).await?, original_roles);
        assert_eq!(fixture.grants(role).await?, [users_read]);
        assert_eq!(fixture.grants(ADMIN_ROLE_ID).await?.len(), 8);
        assert!(
            fixture.grants(USER_ROLE_ID).await?.is_empty(),
            "User stays without permissions"
        );

        // Fail the insert half of a replacement after its deletion has run.
        sqlx::raw_sql(
            "CREATE FUNCTION reject_replacement() RETURNS trigger LANGUAGE plpgsql AS $$
                 BEGIN RAISE EXCEPTION 'fixture write failure'; END $$;
             CREATE TRIGGER reject_grants BEFORE INSERT ON role_permissions
                 FOR EACH ROW EXECUTE FUNCTION reject_replacement();
             CREATE TRIGGER reject_assignments BEFORE INSERT ON user_roles
                 FOR EACH ROW EXECUTE FUNCTION reject_replacement();",
        )
        .execute(&fixture.pool)
        .await?;
        let error = fixture
            .expect(
                Method::PUT,
                &grants_path,
                Some(&admin),
                Some(json!({"permission_ids":[roles_read]})),
                StatusCode::SERVICE_UNAVAILABLE,
            )
            .await?;
        assert!(
            !error.to_string().contains("fixture write failure"),
            "internal SQL error leaked"
        );
        fixture
            .expect(
                Method::PUT,
                &user_roles_path,
                Some(&admin),
                Some(json!({"role_ids":[ADMIN_ROLE_ID]})),
                StatusCode::SERVICE_UNAVAILABLE,
            )
            .await?;
        assert_eq!(fixture.user_roles(member).await?, original_roles);
        assert_eq!(fixture.grants(role).await?, [users_read]);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn management_requires_browser_protection_and_valid_json() -> TestResult {
    with_test_database(|options| async move {
        let fixture = Fixture::new(options).await?;
        let (_, admin) = fixture.admin().await?;
        for (origin, csrf, media_type, body, status, code) in [
            (
                "https://different.example.test",
                Some("1"),
                "application/json",
                r#"{"name":"Foreign"}"#,
                StatusCode::FORBIDDEN,
                "csrf_rejected",
            ),
            (
                ORIGIN,
                None,
                "application/json",
                r#"{"name":"No CSRF"}"#,
                StatusCode::FORBIDDEN,
                "csrf_rejected",
            ),
            (
                ORIGIN,
                Some("1"),
                "application/x-www-form-urlencoded",
                "name=Form",
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "unsupported_media_type",
            ),
            (
                ORIGIN,
                Some("1"),
                "application/json",
                r#"{"name":"Malformed""#,
                StatusCode::BAD_REQUEST,
                "invalid_json",
            ),
        ] {
            let mut request = Request::builder()
                .method(Method::POST)
                .uri("/roles")
                .header(header::ORIGIN, origin)
                .header(header::COOKIE, &admin)
                .header(header::CONTENT_TYPE, media_type);
            if let Some(csrf) = csrf {
                request = request.header("x-csrf-protection", csrf);
            }
            let response = fixture
                .router
                .clone()
                .oneshot(request.body(Body::from(body))?)
                .await?;
            assert_eq!(response.status(), status, "{body}");
            let bytes = to_bytes(response.into_body(), 64 * 1024).await?;
            let response: Value = serde_json::from_slice(&bytes)?;
            assert_eq!(response["error"]["code"], code, "{body}");
        }
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM roles")
            .fetch_one(&fixture.pool)
            .await?;
        assert_eq!(count, 2, "only the built-in roles should exist");
        Ok(())
    })
    .await
}

#[tokio::test]
async fn concurrent_administrators_cannot_disable_each_other() -> TestResult {
    with_test_database(|options| async move {
        let fixture = Fixture::new(options).await?;
        let (first, first_cookie) = fixture.admin().await?;
        let (second, second_cookie) = fixture.account("second@example.test").await?;
        fixture
            .replace_set(
                &format!("/users/{second}/roles"),
                &first_cookie,
                "role_ids",
                &[ADMIN_ROLE_ID],
            )
            .await?;
        let first_path = format!("/users/{first}");
        let second_path = format!("/users/{second}");
        let disable = json!({"is_active":false});
        let mut lock = fixture.pool.begin().await?;
        sqlx::query("SELECT id FROM roles WHERE id = $1 FOR UPDATE")
            .bind(ADMIN_ROLE_ID)
            .execute(&mut *lock)
            .await?;
        let (left, right, ()) = tokio::try_join!(
            fixture.send(
                Method::PATCH,
                &second_path,
                Some(&first_cookie),
                Some(disable.clone())
            ),
            fixture.send(
                Method::PATCH,
                &first_path,
                Some(&second_cookie),
                Some(disable)
            ),
            async {
                // Both requests must authenticate before either can acquire the
                // Admin lock. The rejected write then exercises reauthorization.
                tokio::time::timeout(Duration::from_secs(3), async {
                    loop {
                        let waiting: i64 = sqlx::query_scalar(
                            "SELECT count(*) FROM pg_stat_activity
                             WHERE datname = current_database() AND wait_event_type = 'Lock'",
                        )
                        .fetch_one(&fixture.pool)
                        .await?;
                        if waiting >= 2 {
                            return Ok::<(), sqlx::Error>(());
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await??;
                lock.commit().await?;
                Ok::<(), TestError>(())
            },
        )?;
        let (winner, rejected, survivor, disabled) = if left.status() == StatusCode::OK {
            (left, right, first, second)
        } else {
            (right, left, second, first)
        };
        assert_eq!(
            winner.status(),
            StatusCode::OK,
            "one administrative write must succeed"
        );
        assert_eq!(
            rejected.status(),
            StatusCode::FORBIDDEN,
            "inactive actor lost authorization after locking"
        );
        assert_eq!(fixture.status_version(survivor).await?, (true, 0));
        assert_eq!(fixture.status_version(disabled).await?, (false, 1));
        Ok(())
    })
    .await
}

#[tokio::test]
async fn concurrent_replacements_commit_one_complete_set() -> TestResult {
    with_test_database(|options| async move {
        let fixture = Fixture::new(options).await?;
        let (_, admin) = fixture.admin().await?;
        let (member, _) = fixture.account("member@example.test").await?;
        let alpha = fixture.role(&admin, "Alpha").await?;
        let beta = fixture.role(&admin, "Beta").await?;
        let gamma = fixture.role(&admin, "Gamma").await?;
        let users_read = fixture.permission(&admin, "users.read").await?;
        let roles_read = fixture.permission(&admin, "roles.read").await?;
        let permissions_read = fixture.permission(&admin, "permissions.read").await?;
        let grant_path = format!("/roles/{alpha}/permissions");
        let assignment_path = format!("/users/{member}/roles");
        let first_grants = [users_read, roles_read];
        let second_grants = [roles_read, permissions_read];
        let first_roles = [alpha, beta];
        let second_roles = [beta, gamma];
        tokio::try_join!(
            fixture.replace_set(&grant_path, &admin, "permission_ids", &first_grants),
            fixture.replace_set(&grant_path, &admin, "permission_ids", &second_grants),
            fixture.replace_set(&assignment_path, &admin, "role_ids", &first_roles),
            fixture.replace_set(&assignment_path, &admin, "role_ids", &second_roles),
        )?;
        let grants = fixture.grants(alpha).await?;
        let mut expected_grants = [[users_read, roles_read], [roles_read, permissions_read]];
        for set in &mut expected_grants {
            set.sort_unstable();
        }
        assert!(
            expected_grants.iter().any(|set| set == grants.as_slice()),
            "{grants:?}"
        );
        let roles = fixture.user_roles(member).await?;
        let mut expected_roles = [[USER_ROLE_ID, alpha, beta], [USER_ROLE_ID, beta, gamma]];
        for set in &mut expected_roles {
            set.sort_unstable();
        }
        assert!(
            expected_roles.iter().any(|set| set == roles.as_slice()),
            "{roles:?}"
        );
        assert_eq!(fixture.status_version(member).await?, (true, 0));
        Ok(())
    })
    .await
}

#[tokio::test]
async fn retry_rechecks_administrator_authorization_before_modifying_status() -> TestResult {
    with_test_database(|options| async move {
        let fixture = Fixture::new(options).await?;
        let (_, admin) = fixture.admin().await?;
        let (member, _) = fixture.account("member@example.test").await?;

        // Sequence state survives the first attempt's rollback and makes the view
        // hide Admin assignments before the retry reads authorization again.
        sqlx::raw_sql(
            "CREATE SEQUENCE management_attempt;
             ALTER TABLE user_roles RENAME TO stored_user_roles;
             CREATE VIEW user_roles AS
                 SELECT user_id, role_id FROM stored_user_roles
                 WHERE role_id <> '00000000-0000-4000-8000-000000000002'
                    OR NOT (SELECT is_called FROM management_attempt);
             CREATE FUNCTION fail_first_attempt() RETURNS trigger LANGUAGE plpgsql AS $$
                 BEGIN
                     IF nextval('management_attempt') = 1 THEN
                         RAISE EXCEPTION 'fixture serialization failure' USING ERRCODE = '40001';
                     END IF;
                     RETURN NEW;
                 END $$;
             CREATE TRIGGER fail_first_attempt BEFORE UPDATE ON users
                 FOR EACH ROW EXECUTE FUNCTION fail_first_attempt();",
        )
        .execute(&fixture.pool)
        .await?;
        let path = format!("/users/{member}");
        fixture
            .set_status(&path, &admin, false, StatusCode::FORBIDDEN)
            .await?;
        let attempt: (i64, bool) =
            sqlx::query_as("SELECT last_value, is_called FROM management_attempt")
                .fetch_one(&fixture.pool)
                .await?;
        assert_eq!(attempt, (1, true), "one write attempt reached the trigger");
        assert_eq!(fixture.status_version(member).await?, (true, 0));
        Ok(())
    })
    .await
}
