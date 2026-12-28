//! HTTP response projections for role reads.

use super::model::{Role, RoleDetail};
use serde::Serialize;
use uuid::Uuid;

/// The role fields returned in directory and detail responses.
#[derive(Serialize)]
pub(crate) struct RoleResponse {
    /// The role identifier.
    id: Uuid,
    /// The role's display name.
    name: String,
    /// The optional description.
    description: Option<String>,
    /// Whether this role is a built-in.
    is_builtin: bool,
}

/// Converts the public role fields into the HTTP response.
impl From<Role> for RoleResponse {
    /// Move the public role fields into the response.
    fn from(role: Role) -> Self {
        Self {
            id: role.id,
            name: role.name,
            description: role.description,
            is_builtin: role.is_builtin,
        }
    }
}

/// The role fields and explicit permission assignments.
#[derive(Serialize)]
pub(crate) struct RoleDetailResponse {
    /// The same fields returned by the directory.
    #[serde(flatten)]
    role: RoleResponse,
    /// The assigned permission UUIDs, in ascending order.
    permission_ids: Vec<Uuid>,
}

/// Converts the role projection and retains its permission assignments.
impl From<RoleDetail> for RoleDetailResponse {
    /// Move the role and permission IDs into the response.
    fn from(detail: RoleDetail) -> Self {
        Self {
            role: detail.role.into(),
            permission_ids: detail.permission_ids,
        }
    }
}
