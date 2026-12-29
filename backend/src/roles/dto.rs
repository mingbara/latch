//! HTTP request and response projections for role reads and writes.

use super::model::{Role, RoleDetail};
use serde::{Deserialize, Deserializer, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

/// The role fields returned in directory and detail responses.
#[derive(Serialize, ToSchema)]
pub(crate) struct RoleResponse {
    /// The role identifier.
    #[schema(example = "9e11d5e4-6c47-49c1-b0c8-b727c7b18c82")]
    id: Uuid,
    /// The role's display name.
    #[schema(min_length = 1, max_length = 64, example = "Reader")]
    name: String,
    /// The role description, or null.
    #[schema(
        required = true,
        max_length = 500,
        example = "Read the account directory"
    )]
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
#[derive(Serialize, ToSchema)]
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

/// JSON object for creating a custom role.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields, untagged)]
pub(crate) enum CreateRoleRequest {
    /// Create a role with a name and an optional description.
    Object {
        /// Proposed name. After trimming it must contain 1 to 64 Unicode scalar values,
        /// and U+0000 is forbidden.
        #[schema(min_length = 1, pattern = r"^[^\u0000]*$", example = "Reader")]
        name: String,
        /// Optional role description. Whitespace is preserved and U+0000 is forbidden.
        #[schema(
            max_length = 500,
            pattern = r"^[^\u0000]*$",
            example = "Read the account directory"
        )]
        description: Option<String>,
    },
}

/// JSON object for updating custom role fields.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields, untagged)]
pub(crate) enum UpdateRoleRequest {
    /// Update at least one named field, with null allowed for clearing the description.
    Object {
        /// New name. After trimming it must contain 1 to 64 Unicode scalar values,
        /// and U+0000 is forbidden.
        #[schema(value_type = String, required = false, min_length = 1, pattern = r"^[^\u0000]*$", example = "Reader")]
        #[serde(default, deserialize_with = "present_name")]
        name: Option<String>,
        /// New description or explicit null. Whitespace is preserved and U+0000 is forbidden.
        #[schema(value_type = Option<String>, max_length = 500, pattern = r"^[^\u0000]*$", example = "Read the account directory")]
        #[serde(default, deserialize_with = "present_description")]
        description: Option<Option<String>>,
    },
}

/// JSON object carrying the complete set of desired grants.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields, untagged)]
pub(crate) enum ReplacePermissionsRequest {
    /// Replace all permission assignments.
    Object {
        /// Desired delegable permission IDs. Duplicate IDs are collapsed and an
        /// empty array removes all grants.
        #[schema(example = json!([]))]
        permission_ids: Vec<Uuid>,
    },
}

/// Distinguish an omitted name from an invalid JSON null.
fn present_name<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    String::deserialize(deserializer).map(Some)
}

/// Preserve explicit null as a request to clear the description.
fn present_description<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(deserializer).map(Some)
}

#[cfg(test)]
mod management_tests {
    //! Verify the mutation object shape before command validation.

    use super::*;

    #[test]
    fn role_update_preserves_null_and_omission() {
        assert!(matches!(
            serde_json::from_str::<UpdateRoleRequest>(r#"{"description":null}"#),
            Ok(UpdateRoleRequest::Object {
                name: None,
                description: Some(None)
            })
        ));
        assert!(matches!(
            serde_json::from_str::<UpdateRoleRequest>(r#"{"name":"Reader"}"#),
            Ok(UpdateRoleRequest::Object {
                name: Some(_),
                description: None
            })
        ));
        assert!(serde_json::from_str::<UpdateRoleRequest>(r#"{"name":null}"#).is_err());
    }

    #[test]
    fn role_mutations_reject_positional_and_unknown_fields() {
        assert!(serde_json::from_str::<CreateRoleRequest>(r#"["Reader"]"#).is_err());
        assert!(
            serde_json::from_str::<CreateRoleRequest>(r#"{"name":"Reader","name":"Writer"}"#)
                .is_err()
        );
        assert!(serde_json::from_str::<UpdateRoleRequest>(r#"{"role_ids":[]}"#).is_err());
        assert!(serde_json::from_str::<ReplacePermissionsRequest>(r#"[[]]"#).is_err());
    }
}
