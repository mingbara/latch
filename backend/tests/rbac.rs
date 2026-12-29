//! PostgreSQL integration tests for permission resolution and the RBAC read routes.

mod common;

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
    response::Response,
};
use common::{TestResult, with_test_database};
use latch::{app, database, roles::ADMIN_ROLE_ID};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tower::ServiceExt;
use uuid::Uuid;

/// Error type shared by HTTP and database fixture helpers.
type TestError = Box<dyn std::error::Error + Send + Sync>;

/// Trusted browser origin for test requests.
const ORIGIN: &str = "https://latch.example.test";
/// Password shared by disposable test accounts.
const PASSWORD: &str = "rbac-test-password";

/// Register an account and return its ID and the cookie from a subsequent login.
async fn register_and_login(router: &Router, email: &str) -> Result<(Uuid, String), TestError> {
    let registration = submit_credentials(router, "/auth/register", email).await?;
    assert_eq!(registration.status(), StatusCode::CREATED);
    let id = serde_json::from_value(response_json(registration).await?["id"].clone())?;

    let login = submit_credentials(router, "/auth/login", email).await?;
    assert_eq!(login.status(), StatusCode::OK);
    let cookie = login.headers()[header::SET_COOKIE]
        .to_str()?
        .split(';')
        .next()
        .expect("cookie pair")
        .to_owned();
    Ok((id, cookie))
}

/// Submit test credentials with the trusted browser origin and CSRF header.
async fn submit_credentials(
    router: &Router,
    path: &str,
    email: &str,
) -> Result<Response, TestError> {
    let request = Request::builder()
        .method(Method::POST)
        .uri(path)
        .header(header::ORIGIN, ORIGIN)
        .header("x-csrf-protection", "1")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"email": email, "password": PASSWORD}).to_string(),
        ))?;
    Ok(router.clone().oneshot(request).await?)
}

/// Send a GET with an optional browser cookie and verify its status and cache policy.
async fn get(
    router: &Router,
    path: &str,
    cookie: Option<&str>,
    status: StatusCode,
) -> Result<Value, TestError> {
    let mut request = Request::builder().uri(path);
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    let response = router.clone().oneshot(request.body(Body::empty())?).await?;
    assert_eq!(response.status(), status, "{path}");
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "no-store",
        "{path}"
    );
    response_json(response).await
}

/// Parse a bounded JSON response body.
async fn response_json(response: Response) -> Result<Value, TestError> {
    Ok(serde_json::from_slice(
        &to_bytes(response.into_body(), 64 * 1024).await?,
    )?)
}

/// Assign a role directly while the management write routes are pending.
async fn assign_role(pool: &PgPool, user: Uuid, role: Uuid) -> TestResult {
    sqlx::query("INSERT INTO user_roles (user_id, role_id) VALUES ($1, $2)")
        .bind(user)
        .bind(role)
        .execute(pool)
        .await?;
    Ok(())
}

/// Create a test role and attach its seeded permission codes.
async fn create_role(pool: &PgPool, name: &str, codes: &[&str]) -> Result<Uuid, TestError> {
    let role = Uuid::new_v4();
    sqlx::query("INSERT INTO roles (id, name) VALUES ($1, $2)")
        .bind(role)
        .bind(name)
        .execute(pool)
        .await?;
    let grants = sqlx::query(
        "INSERT INTO role_permissions (role_id, permission_id)
         SELECT $1, id FROM permissions WHERE name = ANY($2)",
    )
    .bind(role)
    .bind(codes)
    .execute(pool)
    .await?;
    assert_eq!(grants.rows_affected(), codes.len() as u64);
    Ok(role)
}

#[tokio::test]
async fn read_routes_enforce_permissions_and_return_public_projections() -> TestResult {
    with_test_database(|options| async move {
        let pool = PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        let router = app::router(pool.clone(), ORIGIN);
        let (reader, reader_cookie) = register_and_login(&router, "reader@example.test").await?;
        let (admin, admin_cookie) = register_and_login(&router, "admin@example.test").await?;
        assign_role(&pool, admin, ADMIN_ROLE_ID).await?;

        let user_path = format!("/users/{reader}");
        let admin_role_path = format!("/roles/{ADMIN_ROLE_ID}");
        for path in [
            "/users",
            &user_path,
            "/roles",
            &admin_role_path,
            "/permissions",
        ] {
            get(&router, path, None, StatusCode::UNAUTHORIZED).await?;
            get(&router, path, Some(&reader_cookie), StatusCode::FORBIDDEN).await?;
        }

        let admin_cookie = Some(admin_cookie.as_str());
        for path in [
            format!("/users/{}", Uuid::nil()),
            format!("/roles/{}", Uuid::nil()),
        ] {
            get(&router, &path, Some(&reader_cookie), StatusCode::FORBIDDEN).await?;
            get(&router, &path, admin_cookie, StatusCode::NOT_FOUND).await?;
        }

        for path in ["/users/invalid", "/roles/invalid"] {
            get(
                &router,
                path,
                admin_cookie,
                StatusCode::UNPROCESSABLE_ENTITY,
            )
            .await?;
        }

        let user = get(&router, &user_path, admin_cookie, StatusCode::OK).await?;
        assert_eq!(
            user,
            json!({
                "id": reader, "email": "reader@example.test", "is_active": true,
                "created_at": user["created_at"], "updated_at": user["updated_at"],
                "role_ids": [latch::roles::USER_ROLE_ID],
            }),
        );
        for field in ["created_at", "updated_at"] {
            let timestamp = time::OffsetDateTime::parse(
                user[field].as_str().expect("timestamp string"),
                &time::format_description::well_known::Rfc3339,
            )?;
            assert_eq!(timestamp.offset(), time::UtcOffset::UTC);
        }

        let catalog = get(&router, "/permissions", admin_cookie, StatusCode::OK).await?;
        let catalog = catalog.as_array().expect("permission array");
        let mut permission_ids = Vec::new();
        let mut names = Vec::new();
        for entry in catalog {
            let id: Uuid = serde_json::from_value(entry["id"].clone())?;
            let name = entry["name"].as_str().expect("permission name");
            assert_eq!(
                *entry,
                json!({"id": id, "name": name, "description": entry["description"]}),
            );
            assert!(entry["description"].is_string());
            permission_ids.push(id);
            names.push(name);
        }
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "permissions.read",
                "roles.create",
                "roles.delete",
                "roles.read",
                "roles.update",
                "users.assign_roles",
                "users.read",
                "users.update",
            ],
        );

        let role = get(&router, &admin_role_path, admin_cookie, StatusCode::OK).await?;
        let mut grants: Vec<Uuid> = serde_json::from_value(role["permission_ids"].clone())?;
        grants.sort_unstable();
        permission_ids.sort_unstable();
        assert_eq!(grants, permission_ids);
        assert_eq!(
            role,
            json!({
                "id": ADMIN_ROLE_ID, "name": "Admin",
                "description": "Built-in administrator role", "is_builtin": true,
                "permission_ids": role["permission_ids"],
            }),
        );
        let custom_role = create_role(&pool, "Unassigned", &[]).await?;
        let role = get(
            &router,
            &format!("/roles/{custom_role}"),
            admin_cookie,
            StatusCode::OK,
        )
        .await?;
        assert_eq!(
            role,
            json!({
                "id": custom_role, "name": "Unassigned", "description": null,
                "is_builtin": false, "permission_ids": [],
            }),
        );

        // Force equal timestamps so both lists must use the UUID tiebreaker.
        sqlx::query("UPDATE users SET created_at = '2026-01-01T00:00:00Z'")
            .execute(&pool)
            .await?;
        sqlx::query("UPDATE roles SET created_at = '2026-01-01T00:00:00Z'")
            .execute(&pool)
            .await?;
        let mut users = [reader, admin];
        users.sort_unstable();
        let mut roles = [latch::roles::USER_ROLE_ID, ADMIN_ROLE_ID, custom_role];
        roles.sort_unstable();
        for (path, ids) in [("/users", users.as_slice()), ("/roles", roles.as_slice())] {
            let default_page = get(&router, path, admin_cookie, StatusCode::OK).await?;
            assert_eq!(default_page["page"], json!(1));
            assert_eq!(default_page["per_page"], json!(20));
            assert_eq!(default_page["total"], json!(ids.len()));
            assert_eq!(
                default_page["items"].as_array().expect("items").len(),
                ids.len()
            );
            for (index, id) in ids.iter().enumerate() {
                let page_number = index + 1;
                let page = get(
                    &router,
                    &format!("{path}?page={page_number}&per_page=1"),
                    admin_cookie,
                    StatusCode::OK,
                )
                .await?;
                assert_eq!(
                    page,
                    json!({
                        "items": [default_page["items"][index]],
                        "page": page_number, "per_page": 1, "total": ids.len(),
                    }),
                );
                assert_eq!(page["items"][0]["id"], json!(id));
            }
            let empty_page = get(
                &router,
                &format!("{path}?page={}&per_page=1", ids.len() + 1),
                admin_cookie,
                StatusCode::OK,
            )
            .await?;
            assert_eq!(empty_page["items"], json!([]));
            assert_eq!(empty_page["total"], json!(ids.len()));
            for query in ["page=0", "per_page=0", "per_page=101"] {
                get(
                    &router,
                    &format!("{path}?{query}"),
                    admin_cookie,
                    StatusCode::UNPROCESSABLE_ENTITY,
                )
                .await?;
            }
        }
        let users = get(&router, "/users", admin_cookie, StatusCode::OK).await?;
        for item in users["items"].as_array().expect("users") {
            assert_eq!(
                *item,
                json!({
                    "id": item["id"], "email": item["email"], "is_active": true,
                    "created_at": item["created_at"], "updated_at": item["updated_at"],
                }),
            );
        }
        let roles = get(&router, "/roles", admin_cookie, StatusCode::OK).await?;
        for item in roles["items"].as_array().expect("roles") {
            assert_eq!(
                *item,
                json!({
                    "id": item["id"], "name": item["name"],
                    "description": item["description"], "is_builtin": item["is_builtin"],
                }),
            );
        }
        Ok(())
    })
    .await
}

#[tokio::test]
async fn same_session_observes_permission_union_and_revocation() -> TestResult {
    with_test_database(|options| async move {
        let pool = PgPoolOptions::new().connect_with(options).await?;
        database::initialize(&pool).await?;
        let router = app::router(pool.clone(), ORIGIN);
        let (reader, cookie) = register_and_login(&router, "reader@example.test").await?;
        let cookie = Some(cookie.as_str());
        let accounts = create_role(&pool, "Accounts", &["users.read"]).await?;
        let directory = create_role(&pool, "Directory", &["users.read", "roles.read"]).await?;

        get(&router, "/users", cookie, StatusCode::FORBIDDEN).await?;
        assign_role(&pool, reader, accounts).await?;
        get(&router, "/users", cookie, StatusCode::OK).await?;
        get(&router, "/roles", cookie, StatusCode::FORBIDDEN).await?;
        assign_role(&pool, reader, directory).await?;
        get(&router, "/roles", cookie, StatusCode::OK).await?;
        get(&router, "/permissions", cookie, StatusCode::FORBIDDEN).await?;
        let me = get(&router, "/auth/me", cookie, StatusCode::OK).await?;
        assert_eq!(me["roles"], json!(["Accounts", "Directory", "User"]));
        assert_eq!(me["permissions"], json!(["roles.read", "users.read"]));

        sqlx::query("DELETE FROM role_permissions WHERE role_id = $1")
            .bind(directory)
            .execute(&pool)
            .await?;
        get(&router, "/roles", cookie, StatusCode::FORBIDDEN).await?;
        get(&router, "/users", cookie, StatusCode::OK).await?;

        sqlx::query("DELETE FROM user_roles WHERE user_id = $1 AND role_id = $2")
            .bind(reader)
            .bind(accounts)
            .execute(&pool)
            .await?;
        get(&router, "/users", cookie, StatusCode::FORBIDDEN).await?;
        let me = get(&router, "/auth/me", cookie, StatusCode::OK).await?;
        assert_eq!(me["permissions"], json!([]));

        let catalog = create_role(&pool, "Catalog", &["permissions.read"]).await?;
        assign_role(&pool, reader, catalog).await?;
        get(&router, "/permissions", cookie, StatusCode::OK).await?;
        get(&router, "/users", cookie, StatusCode::FORBIDDEN).await?;
        get(&router, "/roles", cookie, StatusCode::FORBIDDEN).await?;
        Ok(())
    })
    .await
}

#[tokio::test]
async fn direct_permission_query_uses_actor_id_without_session_storage() -> TestResult {
    with_test_database(|options| async move {
        let pool = PgPoolOptions::new().connect_with(options).await?;
        sqlx::migrate!().run(&pool).await?;
        let actor = Uuid::new_v4();
        sqlx::query("INSERT INTO users (id, email, password_hash) VALUES ($1, $2, $3)")
            .bind(actor)
            .bind("direct@example.test")
            .bind("unused-fixture-hash")
            .execute(&pool)
            .await?;
        let permissions = latch::permissions::PgPermissions::new(pool.clone());

        assert!(!permissions.allows(actor, "users.read").await?);
        assign_role(&pool, actor, ADMIN_ROLE_ID).await?;
        assert!(permissions.allows(actor, "users.read").await?);
        assert!(!permissions.allows(actor, "unknown.permission").await?);
        assert!(!permissions.allows(Uuid::nil(), "users.read").await?);
        sqlx::query("DELETE FROM user_roles WHERE user_id = $1")
            .bind(actor)
            .execute(&pool)
            .await?;
        assert!(!permissions.allows(actor, "users.read").await?);
        Ok(())
    })
    .await
}
