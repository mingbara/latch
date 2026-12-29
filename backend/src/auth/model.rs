//! Authentication use-case inputs, outputs, and validation.

use super::{error::InvalidRegistration, policy};

/// An account registration with a normalized email and the original password.
pub(super) struct Registration {
    /// The lowercase ASCII login email.
    email: String,
    /// The validated password, including any whitespace.
    password: String,
}

/// Validates and consumes registration commands.
impl Registration {
    /// Validates the inputs and normalizes the email for storage.
    ///
    /// # Errors
    ///
    /// Returns the invalid field if the email or password fails its policy.
    pub(super) fn new(email: &str, password: String) -> Result<Self, InvalidRegistration> {
        let email = email.trim();
        if !policy::valid_email(email) {
            return Err(InvalidRegistration::Email);
        }
        if !policy::valid_password(&password) {
            return Err(InvalidRegistration::Password);
        }
        Ok(Self {
            email: policy::normalize_email(email),
            password,
        })
    }

    /// Consumes the command and returns its email and password for registration.
    pub(super) fn into_parts(self) -> (String, String) {
        (self.email, self.password)
    }
}

/// The account projection returned by login and the self-service query.
pub(super) struct Me {
    /// The public account fields.
    pub(super) user: crate::users::User,
    /// Assigned role names, sorted and deduplicated.
    pub(super) roles: Vec<String>,
    /// Effective permission names, sorted and deduplicated.
    pub(super) permissions: Vec<String>,
}

#[cfg(test)]
mod tests {
    //! Check how registration transforms email and preserves password input.

    use super::*;

    #[test]
    fn normalizes_email_and_preserves_password_whitespace() {
        let password = "  密碼好測試一二三四五六七八  ";
        let registration = Registration::new("  D.E+Tag@Example.TEST\n", password.into())
            .ok()
            .expect("valid registration");
        assert_eq!(registration.email, "d.e+tag@example.test");
        assert_eq!(registration.password, password);
    }
}
