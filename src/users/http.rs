//! Authorized user directory queries.

use super::{
    PgUsers,
    dto::{Page, Pagination},
};
use crate::{error::HttpError, extractors::CurrentUser};
use axum::{
    Json,
    extract::{Query, State, rejection::QueryRejection},
};

/// Return one validated page after the route has checked users.read.
pub(crate) async fn list(
    _: CurrentUser,
    State(store): State<PgUsers>,
    query: Result<Query<Pagination>, QueryRejection>,
) -> Result<Json<Page>, HttpError> {
    let Query(params) = query.map_err(|_| HttpError::InvalidFields)?;
    let page = params.page.unwrap_or(1);
    let per_page = params.per_page.unwrap_or(20);
    if page == 0 || !(1..=100).contains(&per_page) {
        return Err(HttpError::InvalidFields);
    }
    let (users, total) = store
        .page(per_page.into(), i64::from(page - 1) * i64::from(per_page))
        .await
        .map_err(|_| HttpError::DatabaseUnavailable)?;
    Ok(Json(Page {
        page,
        per_page,
        total,
        items: users.into_iter().map(Into::into).collect(),
    }))
}
