//! HTTP route composition, authorization layers, and adapter injection.

use std::sync::Arc;

use axum::{
    Router, middleware,
    routing::{MethodRouter, delete, get, patch, post, put},
};
use sqlx::PgPool;

use crate::{
    auth,
    config::{DEFAULT_HASH_CONCURRENCY, Environment},
    error::HttpError,
    extractors, permissions, roles, users,
};

use crate::roles::ManagementOperation;

use super::{
    health::ready,
    middleware::{CachePolicy, trace_request},
    swagger,
};

/// Build the HTTP router with a shared PostgreSQL pool and default hash concurrency.
///
/// Supply the canonical origin for mutations. This helper always issues Secure cookies.
/// The server uses the transport policy from its validated configuration.
/// The caller provides a pool whose schema is ready before accepting traffic.
/// This helper does not mount development documentation.
///
/// # Examples
///
/// The router can be constructed with a lazy pool without opening a connection.
///
/// ```
/// use latch::app;
/// use sqlx::postgres::PgPoolOptions;
///
/// # #[tokio::main]
/// # async fn main() -> Result<(), sqlx::Error> {
/// let pool = PgPoolOptions::new().connect_lazy("postgres://localhost/latch")?;
/// let router = app::router(pool, "http://localhost:3000");
/// # drop(router);
/// # Ok(())
/// # }
/// ```
pub fn router(pool: PgPool, origin: &str) -> Router {
    build_router(
        pool.clone(),
        origin,
        DEFAULT_HASH_CONCURRENCY,
        auth::Sessions::new(pool, true),
        auth::AuthLimits::new(Default::default()),
        Environment::Production,
    )
}

/// Inject account, authorization and session adapters into the HTTP routes.
///
/// Mount the API reference when the server runs in development mode.
pub(super) fn build_router(
    pool: PgPool,
    origin: &str,
    hash_concurrency: usize,
    sessions: auth::Sessions,
    limits: auth::AuthLimits,
    environment: Environment,
) -> Router {
    let accounts = auth::PgAuth(pool.clone());
    let grants = permissions::PgPermissions::new(pool.clone());
    let user_directory = Router::new()
        .route("/users", get(users::list::<users::PgUsers>))
        .route("/users/{id}", get(users::detail::<users::PgUsers>))
        .with_state(users::PgUsers(pool.clone()))
        .route_layer(middleware::from_fn_with_state(
            extractors::RequirePermission(permissions::USERS_READ),
            extractors::authorize::<permissions::PgPermissions>,
        ));
    let role_directory = Router::new()
        .route("/roles", get(roles::list::<roles::PgRoles>))
        .route("/roles/{id}", get(roles::detail::<roles::PgRoles>))
        .with_state(roles::PgRoles(pool.clone()))
        .route_layer(middleware::from_fn_with_state(
            extractors::RequirePermission(permissions::ROLES_READ),
            extractors::authorize::<permissions::PgPermissions>,
        ));
    let permission_catalog = Router::new()
        .route(
            "/permissions",
            get(permissions::list::<permissions::PgPermissions>),
        )
        .with_state(grants.clone())
        .route_layer(middleware::from_fn_with_state(
            extractors::RequirePermission(permissions::PERMISSIONS_READ),
            extractors::authorize::<permissions::PgPermissions>,
        ));
    let management = Router::new()
        .route(
            "/users/{id}",
            require_management_permission(
                patch(users::update_status::<users::PgUserStatus>),
                ManagementOperation::SetUserStatus,
            ),
        )
        .with_state(users::PgUserStatus(pool.clone()))
        .route(
            "/users/{id}/roles",
            require_management_permission(
                put(users::replace_roles::<roles::PgUserRoles>),
                ManagementOperation::ReplaceUserRoles,
            ),
        )
        .with_state(roles::PgUserRoles(pool.clone()))
        .route(
            "/roles",
            require_management_permission(
                post(roles::create::<roles::PgRoleManagement>),
                ManagementOperation::CreateRole,
            ),
        )
        .route(
            "/roles/{id}",
            require_management_permission(
                patch(roles::update::<roles::PgRoleManagement>),
                ManagementOperation::UpdateRole,
            )
            .merge(require_management_permission(
                delete(roles::delete::<roles::PgRoleManagement>),
                ManagementOperation::DeleteRole,
            )),
        )
        .route(
            "/roles/{id}/permissions",
            require_management_permission(
                put(roles::replace_permissions::<roles::PgRoleManagement>),
                ManagementOperation::ReplaceRolePermissions,
            ),
        )
        .with_state(roles::PgRoleManagement(pool.clone()))
        .route_layer(middleware::from_fn_with_state(
            Arc::<str>::from(origin),
            crate::request::check_management_headers,
        ));

    let method_not_allowed = || async { HttpError::MethodNotAllowed };
    let business = user_directory
        .merge(role_directory)
        .merge(permission_catalog)
        .merge(management)
        .layer(axum::Extension(grants))
        .merge(auth::router(
            accounts.clone(),
            auth::PasswordHasher::new(hash_concurrency),
            origin,
            sessions.clone(),
            limits,
        ))
        .layer(axum::Extension(accounts))
        .layer(axum::Extension(sessions))
        // Install the 405 handler before the layer so its responses also carry no-store.
        .method_not_allowed_fallback(method_not_allowed)
        .route_layer(middleware::from_fn_with_state(
            CachePolicy::NoStore,
            trace_request,
        ));

    let infrastructure = Router::new().route("/ready", get(ready)).with_state(pool);
    let infrastructure = match environment {
        Environment::Development => infrastructure.merge(swagger::router()),
        Environment::Production => infrastructure,
    };

    infrastructure
        .method_not_allowed_fallback(method_not_allowed)
        .fallback(|| async { HttpError::NotFound })
        .layer(middleware::from_fn_with_state(
            CachePolicy::Preserve,
            trace_request,
        ))
        .merge(business)
}

/// Reject unauthenticated or unprivileged requests before extracting write inputs.
fn require_management_permission<S>(
    method: MethodRouter<S>,
    operation: ManagementOperation,
) -> MethodRouter<S>
where
    S: Clone + Send + Sync + 'static,
{
    method.layer(middleware::from_fn_with_state(
        extractors::RequirePermission(operation.permission()),
        extractors::authorize::<permissions::PgPermissions>,
    ))
}
