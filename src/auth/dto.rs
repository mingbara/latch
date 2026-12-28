use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use super::{error::InvalidRegistration, model::Registration};
use crate::users::User;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, untagged)]
pub(super) enum RegistrationRequest {
    Object { email: String, password: String },
}

#[derive(Serialize)]
pub(super) struct UserResponse {
    id: Uuid,
    email: String,
    is_active: bool,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    updated_at: OffsetDateTime,
}

impl From<User> for UserResponse {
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

impl TryFrom<RegistrationRequest> for Registration {
    type Error = InvalidRegistration;

    fn try_from(request: RegistrationRequest) -> Result<Self, Self::Error> {
        let RegistrationRequest::Object { email, password } = request;
        Self::new(&email, password)
    }
}

#[cfg(test)]
mod tests {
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
