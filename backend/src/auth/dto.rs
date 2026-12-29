//! JSON request and response types for authentication.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::{error::InvalidRegistration, model::Registration};
pub(super) use crate::users::UserResponse;

/// Accepts only a JSON object with exactly one email and one password.
///
/// The single untagged variant rejects positional arrays. Unknown fields such
/// as `role_ids` are rejected before validation reaches the service.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields, untagged)]
pub(crate) enum RegistrationRequest {
    /// The JSON object accepted by the registration endpoint.
    Object {
        /// The email address, trimmed and lowercased before validation.
        /// The trimmed ASCII address is at most 254 bytes, the local part
        /// at most 64 bytes, and each domain label at most 63 bytes.
        #[schema(example = "member@example.test")]
        email: String,
        /// The submitted password, including any whitespace.
        #[schema(
            write_only,
            min_length = 15,
            max_length = 128,
            example = "fictional passphrase"
        )]
        password: String,
    },
}

/// Validates the request before passing it to the registration service.
impl TryFrom<RegistrationRequest> for Registration {
    /// The invalid registration field.
    type Error = InvalidRegistration;

    /// Builds a registration command from the request object.
    ///
    /// # Errors
    ///
    /// Returns the email or password validation failure.
    fn try_from(request: RegistrationRequest) -> Result<Self, Self::Error> {
        let RegistrationRequest::Object { email, password } = request;
        Self::new(&email, password)
    }
}

/// The exact object used to authenticate an existing account.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields, untagged)]
pub(crate) enum LoginRequest {
    /// The JSON object accepted by the login endpoint.
    Object {
        /// The email address, trimmed and lowercased before validation.
        /// The trimmed ASCII address is at most 254 bytes, the local part
        /// at most 64 bytes, and each domain label at most 63 bytes.
        #[schema(example = "member@example.test")]
        email: String,
        /// The existing password, including any whitespace.
        #[schema(write_only, example = "fictional passphrase")]
        password: String,
    },
}

/// The exact object required for a password change.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields, untagged)]
pub(crate) enum PasswordRequest {
    /// Both credentials retain their original whitespace.
    Object {
        /// Proof of the current credential.
        #[schema(write_only, example = "fictional passphrase")]
        current_password: String,
        /// Proposed replacement.
        #[schema(
            write_only,
            min_length = 15,
            max_length = 128,
            example = "new fictional passphrase"
        )]
        new_password: String,
    },
}

/// Public account data with the current authorization projection.
#[derive(Serialize, ToSchema)]
pub(crate) struct MeResponse {
    /// Public account fields at the top level.
    #[serde(flatten)]
    user: UserResponse,
    /// Sorted role names.
    #[schema(example = json!(["User"]))]
    roles: Vec<String>,
    /// Sorted effective permissions.
    #[schema(example = json!([]))]
    permissions: Vec<String>,
}

/// Convert an authenticated profile into the public Me representation.
impl From<super::model::Me> for MeResponse {
    /// Move public fields into the response.
    fn from(me: super::model::Me) -> Self {
        Self {
            user: me.user.into(),
            roles: me.roles,
            permissions: me.permissions,
        }
    }
}

#[cfg(test)]
mod tests {
    //! Check the accepted JSON shape before domain validation.

    use super::*;

    #[test]
    fn credential_json_requires_exactly_the_documented_object_fields() {
        let valid = r#"{"email":"test@example.test","password":" whitespace kept "}"#;
        assert!(serde_json::from_str::<RegistrationRequest>(valid).is_ok());
        assert!(serde_json::from_str::<LoginRequest>(valid).is_ok());
        for invalid in [
            r#"["test@example.test"," whitespace kept "]"#,
            r#"{"email":"test@example.test","email":"other@example.test","password":" whitespace kept "}"#,
            r#"{"email":"test@example.test","password":" whitespace kept ","role_ids":[]}"#,
        ] {
            assert!(serde_json::from_str::<RegistrationRequest>(invalid).is_err());
            assert!(serde_json::from_str::<LoginRequest>(invalid).is_err());
        }
    }
}
