//! Shared validation and response shape for user and role pages.

use axum::extract::{Query, rejection::QueryRejection};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::{error::HttpError, query::PageWindow};

/// Optional one-based pagination parameters from the URI query.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub(crate) struct PaginationQuery {
    /// Page number, defaulting to one.
    #[param(value_type = i64, required = false, minimum = 1, maximum = 4294967295u32, default = 1)]
    page: Option<u32>,
    /// Number of items, defaulting to twenty.
    #[param(value_type = u32, required = false, minimum = 1, maximum = 100, default = 20)]
    per_page: Option<u32>,
}

/// Converts the HTTP query to a validated directory window.
impl TryFrom<Result<Query<PaginationQuery>, QueryRejection>> for PageWindow {
    type Error = HttpError;

    /// Reject malformed or out-of-range pagination parameters.
    fn try_from(
        query: Result<Query<PaginationQuery>, QueryRejection>,
    ) -> Result<Self, Self::Error> {
        let Query(query) = query.map_err(|_| HttpError::InvalidFields)?;
        Self::new(query.page.unwrap_or(1), query.per_page.unwrap_or(20))
            .ok_or(HttpError::InvalidFields)
    }
}

/// A page of directory results and its pagination metadata.
#[derive(Serialize, ToSchema)]
pub(crate) struct PageResponse<T> {
    /// Items in ascending creation order, with ID as the tie breaker.
    items: Vec<T>,
    /// Current one-based page.
    #[schema(format = Int64, minimum = 1, maximum = 4294967295u32)]
    page: u32,
    /// Requested page size.
    #[schema(minimum = 1, maximum = 100)]
    per_page: u32,
    /// Number of matching items in the same snapshot.
    #[schema(minimum = 0)]
    total: i64,
}

/// Combines a directory window with its snapshot's items and total.
impl<T> PageResponse<T> {
    /// Move the result items into a response with pagination metadata.
    pub(crate) fn new(window: PageWindow, items: Vec<T>, total: i64) -> Self {
        let (page, per_page) = window.bounds();
        Self {
            items,
            page,
            per_page,
            total,
        }
    }
}
