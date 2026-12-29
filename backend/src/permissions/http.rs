//! Authorized reads of the permission catalog.

use axum::{Json, extract::State};

use super::{dto::PermissionResponse, query::PermissionCatalog};
use crate::{error::HttpError, extractors::CurrentUser};

/// Return all catalog entries after the route has checked permissions.read.
pub(crate) async fn list<S: PermissionCatalog>(
    _: CurrentUser,
    State(store): State<S>,
) -> Result<Json<Vec<PermissionResponse>>, HttpError> {
    let entries = store.catalog().await?;
    Ok(Json(entries.into_iter().map(Into::into).collect()))
}
