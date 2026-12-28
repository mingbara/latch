//! Authorized user directory queries and response mapping.

use axum::{
    Extension, Json,
    extract::{
        Path, Query, State,
        rejection::{JsonRejection, PathRejection, QueryRejection},
    },
    http::StatusCode,
};
use uuid::Uuid;

use super::{
    UserResponse,
    dto::{RolesRequest, StatusRequest, UserDetailResponse},
    model::SetStatus,
    query::UserQueries,
    service::UserStatusStore,
};
use crate::{
    app::RequestDeadline,
    error::HttpError,
    extractors::CurrentUser,
    pagination::{PageResponse, PaginationQuery},
    query::PageWindow,
    request::{TRANSACTION_RESPONSE_MARGIN, json_error},
    roles::assignment_service::UserRoleStore,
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

/// Set the target's activity state and return its public fields after commit.
pub(crate) async fn update_status<S: UserStatusStore>(
    actor: CurrentUser,
    State(store): State<S>,
    Extension(deadline): Extension<RequestDeadline>,
    path: Result<Path<Uuid>, PathRejection>,
    json: Result<Json<StatusRequest>, JsonRejection>,
) -> Result<Json<UserResponse>, HttpError> {
    let Path(target) = path.map_err(|_| HttpError::InvalidFields)?;
    let Json(StatusRequest::Object { is_active }) = json.map_err(json_error)?;
    let command = SetStatus {
        actor: actor.id(),
        target,
        active: is_active,
    };
    let user = store
        .set_status(command, deadline.0 - TRANSACTION_RESPONSE_MARGIN)
        .await?;
    Ok(Json(user.into()))
}

/// Replace the target's roles atomically and return an empty response.
pub(crate) async fn replace_roles<S: UserRoleStore>(
    actor: CurrentUser,
    State(store): State<S>,
    Extension(deadline): Extension<RequestDeadline>,
    path: Result<Path<Uuid>, PathRejection>,
    json: Result<Json<RolesRequest>, JsonRejection>,
) -> Result<StatusCode, HttpError> {
    let Path(target) = path.map_err(|_| HttpError::InvalidFields)?;
    let Json(RolesRequest::Object { role_ids }) = json.map_err(json_error)?;
    store
        .replace_roles(
            actor.id(),
            target,
            role_ids,
            deadline.0 - TRANSACTION_RESPONSE_MARGIN,
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
