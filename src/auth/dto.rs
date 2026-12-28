//! JSON request and response types for account registration.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use super::{error::InvalidRegistration, model::Registration};
use crate::users::User;

/// Accepts only a JSON object with exactly one email and one password.
///
/// The single untagged variant rejects positional arrays. Unknown fields such
/// as `role_ids` are rejected before validation reaches the service.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, untagged)]
pub(super) enum RegistrationRequest {
    /// The JSON object accepted by the registration endpoint.
    Object {
        /// The submitted email address, before validation and normalization.
        email: String,
        /// The submitted password, including any whitespace.
        password: String,
    },
}

/// The account fields returned after successful registration.
#[derive(Serialize)]
pub(super) struct UserResponse {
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

#[cfg(test)]
mod tests {
    //! Check the accepted JSON shape before domain validation.

    use super::*;

    #[test]
    fn registration_json_requires_exactly_the_documented_object_fields() {
        let valid = r#"{"email":"test@example.test","password":" whitespace kept "}"#;
        assert!(serde_json::from_str::<RegistrationRequest>(valid).is_ok());
        for invalid in [
            r#"["test@example.test"," whitespace kept "]"#,
            r#"{"email":"test@example.test","email":"other@example.test","password":" whitespace kept "}"#,
            r#"{"email":"test@example.test","password":" whitespace kept ","role_ids":[]}"#,
        ] {
            assert!(serde_json::from_str::<RegistrationRequest>(invalid).is_err());
        }
    }
}
