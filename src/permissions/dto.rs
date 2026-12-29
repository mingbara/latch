//! HTTP response fields for permission catalog entries.

use super::model::Permission;
use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;

/// One public permission catalog entry.
#[derive(Serialize, ToSchema)]
pub(crate) struct PermissionResponse {
    /// The permission UUID.
    #[schema(example = "9e11d5e4-6c47-49c1-b0c8-b727c7b18c82")]
    id: Uuid,
    /// The permission code.
    #[schema(example = "users.read")]
    name: String,
    /// The catalog description, or null.
    #[schema(required = true, example = "Read accounts")]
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
