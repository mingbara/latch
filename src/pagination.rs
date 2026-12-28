//! Shared validation and response shape for user and role pages.

use axum::extract::{Query, rejection::QueryRejection};
use serde::{Deserialize, Serialize};

use crate::{error::HttpError, query::PageWindow};

/// Optional one-based pagination parameters from the URI query.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PaginationQuery {
    /// Page number, defaulting to one.
    page: Option<u32>,
    /// Number of items, defaulting to twenty.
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
#[derive(Serialize)]
pub(crate) struct PageResponse<T> {
    /// Items in ascending creation order, with ID as the tie breaker.
    items: Vec<T>,
    /// Current one-based page.
    page: u32,
    /// Requested page size.
    per_page: u32,
    /// Number of matching items in the same snapshot.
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
