//! Authorized user directory queries and response mapping.

use axum::{
    Json,
    extract::{
        Path, Query, State,
        rejection::{PathRejection, QueryRejection},
    },
};
use uuid::Uuid;

use super::{UserResponse, dto::UserDetailResponse, query::UserQueries};
use crate::{
    error::HttpError,
    extractors::CurrentUser,
    pagination::{PageResponse, PaginationQuery},
    query::PageWindow,
};

/// Return one validated page after the route has checked users.read.
pub(crate) async fn list<S: UserQueries>(
    _: CurrentUser,
    State(store): State<S>,
    query: Result<Query<PaginationQuery>, QueryRejection>,
) -> Result<Json<PageResponse<UserResponse>>, HttpError> {
    let window = PageWindow::try_from(query)?;
    let (users, total) = store.page(&window).await?;
    Ok(Json(PageResponse::new(
        window,
        users.into_iter().map(Into::into).collect(),
        total,
    )))
}

/// Return the specified user and role IDs after the route has checked users.read.
pub(crate) async fn detail<S: UserQueries>(
    _: CurrentUser,
    State(store): State<S>,
    path: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<UserDetailResponse>, HttpError> {
    let Path(id) = path.map_err(|_| HttpError::InvalidFields)?;
    let user = store.detail(id).await?.ok_or(HttpError::NotFound)?;
    Ok(Json(user.into()))
}
