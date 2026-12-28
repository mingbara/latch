//! Role directory and management handlers and response mapping.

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
    dto::{
        CreateRoleRequest, ReplacePermissionsRequest, RoleDetailResponse, RoleResponse,
        UpdateRoleRequest,
    },
    query::RoleQueries,
    service::{self, RoleManagement},
};
use crate::{
    app::RequestDeadline,
    error::HttpError,
    extractors::CurrentUser,
    pagination::{PageResponse, PaginationQuery},
    query::PageWindow,
    request::{TRANSACTION_RESPONSE_MARGIN, json_error},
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

/// Validate a creation request and return the committed custom role.
pub(crate) async fn create<S: RoleManagement>(
    user: CurrentUser,
    State(store): State<S>,
    Extension(deadline): Extension<RequestDeadline>,
    body: Result<Json<CreateRoleRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<RoleResponse>), HttpError> {
    let Json(CreateRoleRequest::Object { name, description }) = body.map_err(json_error)?;
    let role = service::create(
        &store,
        user.id(),
        &name,
        description,
        deadline.0 - TRANSACTION_RESPONSE_MARGIN,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(role.into())))
}

/// Update only the role metadata supplied by the caller.
pub(crate) async fn update<S: RoleManagement>(
    user: CurrentUser,
    State(store): State<S>,
    Extension(deadline): Extension<RequestDeadline>,
    path: Result<Path<Uuid>, PathRejection>,
    body: Result<Json<UpdateRoleRequest>, JsonRejection>,
) -> Result<Json<RoleResponse>, HttpError> {
    let Path(id) = path.map_err(|_| HttpError::InvalidFields)?;
    let Json(UpdateRoleRequest::Object { name, description }) = body.map_err(json_error)?;
    let role = service::update(
        &store,
        user.id(),
        id,
        name,
        description,
        deadline.0 - TRANSACTION_RESPONSE_MARGIN,
    )
    .await?;
    Ok(Json(role.into()))
}

/// Delete an unused custom role.
pub(crate) async fn delete<S: RoleManagement>(
    user: CurrentUser,
    State(store): State<S>,
    Extension(deadline): Extension<RequestDeadline>,
    path: Result<Path<Uuid>, PathRejection>,
) -> Result<StatusCode, HttpError> {
    let Path(id) = path.map_err(|_| HttpError::InvalidFields)?;
    service::delete(
        &store,
        user.id(),
        id,
        deadline.0 - TRANSACTION_RESPONSE_MARGIN,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Replace the role's complete set of delegated permissions.
pub(crate) async fn replace_permissions<S: RoleManagement>(
    user: CurrentUser,
    State(store): State<S>,
    Extension(deadline): Extension<RequestDeadline>,
    path: Result<Path<Uuid>, PathRejection>,
    body: Result<Json<ReplacePermissionsRequest>, JsonRejection>,
) -> Result<StatusCode, HttpError> {
    let Path(id) = path.map_err(|_| HttpError::InvalidFields)?;
    let Json(ReplacePermissionsRequest::Object { permission_ids }) = body.map_err(json_error)?;
    service::replace_permissions(
        &store,
        user.id(),
        id,
        permission_ids,
        deadline.0 - TRANSACTION_RESPONSE_MARGIN,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
