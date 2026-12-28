//! Authenticate once, then check the route's required permission.

use super::CurrentUser;
use crate::{error::HttpError, permissions::PgPermissions};
use axum::{Extension, extract::Request, middleware::Next, response::Response};

/// A permission requirement attached to a route by the application.
#[derive(Clone, Copy)]
pub(crate) struct RequirePermission(pub(crate) &'static str);

/// Reject missing grants or an unavailable permission store before handling the request.
pub(crate) async fn authorize(
    actor: CurrentUser,
    Extension(store): Extension<PgPermissions>,
    axum::extract::State(required): axum::extract::State<RequirePermission>,
    request: Request,
    next: Next,
) -> Result<Response, HttpError> {
    let allowed = store
        .allows(actor.id(), required.0)
        .await
        .map_err(|_| HttpError::DatabaseUnavailable)?;
    tracing::info!(
        operation = "authorize",
        permission = required.0,
        allowed,
        "checked current permissions"
    );
    if !allowed {
        return Err(HttpError::PermissionDenied);
    }
    Ok(next.run(request).await)
}
