//! Authorized role directory queries and response mapping.

use axum::{
    Json,
    extract::{
        Path, Query, State,
        rejection::{PathRejection, QueryRejection},
    },
};
use uuid::Uuid;

use super::{
    dto::{RoleDetailResponse, RoleResponse},
    query::RoleQueries,
};
use crate::{
    error::HttpError,
    extractors::CurrentUser,
    pagination::{PageResponse, PaginationQuery},
    query::PageWindow,
};

/// Return one validated page after the route has checked roles.read.
pub(crate) async fn list<S: RoleQueries>(
    _: CurrentUser,
    State(store): State<S>,
    query: Result<Query<PaginationQuery>, QueryRejection>,
) -> Result<Json<PageResponse<RoleResponse>>, HttpError> {
    let window = PageWindow::try_from(query)?;
    let (roles, total) = store.page(&window).await?;
    Ok(Json(PageResponse::new(
        window,
        roles.into_iter().map(Into::into).collect(),
        total,
    )))
}

/// Return the specified role and permission IDs after the route has checked roles.read.
pub(crate) async fn detail<S: RoleQueries>(
    _: CurrentUser,
    State(store): State<S>,
    path: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<RoleDetailResponse>, HttpError> {
    let Path(id) = path.map_err(|_| HttpError::InvalidFields)?;
    let role = store.detail(id).await?.ok_or(HttpError::NotFound)?;
    Ok(Json(role.into()))
}
