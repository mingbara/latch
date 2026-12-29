//! Public account response fields.

use super::{User, model::UserDetail};
use serde::Serialize;
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

/// The account fields returned in account, profile and directory responses.
#[derive(Serialize, ToSchema)]
pub(crate) struct UserResponse {
    /// The account identifier.
    #[schema(example = "9e11d5e4-6c47-49c1-b0c8-b727c7b18c82")]
    id: Uuid,
    /// The normalized login email.
    #[schema(format = Email, max_length = 254, example = "member@example.test")]
    email: String,
    /// Whether the account can authenticate.
    is_active: bool,
    /// When the account was created, serialized as UTC in RFC 3339 format.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(format = DateTime, example = "2026-01-15T12:00:00Z")]
    created_at: OffsetDateTime,
    /// When the account was last updated, serialized as UTC in RFC 3339 format.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(format = DateTime, example = "2026-01-15T12:00:00Z")]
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

/// The public account fields and assigned role identifiers.
#[derive(Serialize, ToSchema)]
pub(crate) struct UserDetailResponse {
    /// The same fields returned by the directory.
    #[serde(flatten)]
    user: UserResponse,
    /// The assigned role UUIDs in ascending order.
    role_ids: Vec<Uuid>,
}

/// Converts the account projection and retains its role assignments.
impl From<UserDetail> for UserDetailResponse {
    /// Move the public user fields and assignments into the response.
    fn from(detail: UserDetail) -> Self {
        Self {
            user: detail.user.into(),
            role_ids: detail.role_ids,
        }
    }
}

/// The exact JSON object accepted for an account status change.
#[derive(serde::Deserialize, ToSchema)]
#[serde(deny_unknown_fields, untagged)]
pub(crate) enum StatusRequest {
    /// The desired account activity state.
    Object {
        /// Whether the account may authenticate.
        #[schema(example = true)]
        is_active: bool,
    },
}

/// The exact JSON object accepted for replacement of a user's roles.
#[derive(serde::Deserialize, ToSchema)]
#[serde(deny_unknown_fields, untagged)]
pub(crate) enum RolesRequest {
    /// The replacement role IDs.
    Object {
        /// Explicit role IDs. Duplicate IDs are collapsed, and an empty array
        /// retains only the default User role.
        #[schema(example = json!([]))]
        role_ids: Vec<Uuid>,
    },
}
