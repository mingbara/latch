use super::{error::InvalidRegistration, policy};

pub(super) struct Registration {
    email: String,
    password: String,
}

impl Registration {
    pub(super) fn new(email: &str, password: String) -> Result<Self, InvalidRegistration> {
        let email = email.trim();
        if !policy::valid_email(email) {
            return Err(InvalidRegistration::Email);
        }
        if !policy::valid_password(&password) {
            return Err(InvalidRegistration::Password);
        }
        Ok(Self {
            email: email.to_ascii_lowercase(),
            password,
        })
    }

    pub(super) fn into_parts(self) -> (String, String) {
        (self.email, self.password)
    }
}

#[cfg(test)]
mod tests {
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
