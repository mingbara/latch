//! User list parameters and public response fields.

use super::User;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

/// Requested one-based page and size.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pagination {
    /// Page number, defaulting to one.
    pub(crate) page: Option<u32>,
    /// Number of items, defaulting to twenty.
    pub(crate) per_page: Option<u32>,
}

/// One page of public account data.
#[derive(Serialize)]
pub(crate) struct Page {
    /// Accounts in ascending creation order.
    pub(crate) items: Vec<UserResponse>,
    /// Current one-based page.
    pub(crate) page: u32,
    /// Requested page size.
    pub(crate) per_page: u32,
    /// Total accounts in the same snapshot.
    pub(crate) total: i64,
}

/// The account fields returned in account, profile and directory responses.
#[derive(Serialize)]
pub(crate) struct UserResponse {
    /// The account identifier.
    id: Uuid,
    /// The normalized login email.
    email: String,
    /// Whether the account can authenticate.
    is_active: bool,
    /// When the account was created, serialized as UTC in RFC 3339 format.
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
    /// When the account was last updated, serialized as UTC in RFC 3339 format.
    #[serde(with = "time::serde::rfc3339")]
    updated_at: OffsetDateTime,
}

/// Converts the user projection to the HTTP response with UTC timestamps.
impl From<User> for UserResponse {
    /// Moves the email into the response and converts both timestamps to UTC.
    fn from(user: User) -> Self {
        Self {
            id: user.id,
            email: user.email,
            is_active: user.is_active,
            created_at: user.created_at.to_offset(time::UtcOffset::UTC),
            updated_at: user.updated_at.to_offset(time::UtcOffset::UTC),
        }
    }
}
