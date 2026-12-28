//! HTTP response fields for permission catalog entries.

use super::model::Permission;
use serde::Serialize;
use uuid::Uuid;

/// One public permission catalog entry.
#[derive(Serialize)]
pub(crate) struct PermissionResponse {
    /// The permission UUID.
    id: Uuid,
    /// The permission code.
    name: String,
    /// The optional description.
    description: Option<String>,
}

/// Converts a permission catalog entry to its HTTP representation.
impl From<Permission> for PermissionResponse {
    /// Move catalog fields into the response.
    fn from(permission: Permission) -> Self {
        Self {
            id: permission.id,
            name: permission.name,
            description: permission.description,
        }
    }
}
