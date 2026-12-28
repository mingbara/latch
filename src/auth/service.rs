use std::{future::Future, time::Instant};

use crate::users::User;

pub(super) trait RegistrationStore {
    fn register(
        &self,
        email: &str,
        password_hash: &str,
        deadline: Instant,
    ) -> impl Future<Output = Result<User, RegistrationError>> + Send;
}

pub(super) enum RegistrationError {
    EmailConflict,
    Unavailable,
    OutcomeUnknown,
    HashCapacity,
    HashFailed,
}

pub(super) enum InvalidRegistration {
    Email,
    Password,
}

pub(super) struct Registration {
    email: String,
    password: String,
}

impl Registration {
    pub(super) fn new(email: &str, password: String) -> Result<Self, InvalidRegistration> {
        let email = email.trim();
        if !valid_email(email) {
            return Err(InvalidRegistration::Email);
        }
        if !(15..=128).contains(&password.chars().count()) {
            return Err(InvalidRegistration::Password);
        }
        Ok(Self {
            email: email.to_ascii_lowercase(),
            password,
        })
    }
}

fn valid_email(email: &str) -> bool {
    const ATOM_PUNCTUATION: &str = "!#$%&'*+-/=?^_`{|}~";

    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };

    email.len() <= 254
        && local.len() <= 64
        && local.split('.').all(|atom| {
            !atom.is_empty()
                && atom.chars().all(|character| {
                    character.is_ascii_alphanumeric() || ATOM_PUNCTUATION.contains(character)
                })
        })
        && domain.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

pub(super) async fn register(
    store: &impl RegistrationStore,
    hash_password: impl AsyncFnOnce(String) -> Result<String, RegistrationError>,
    registration: Registration,
    deadline: Instant,
) -> Result<User, RegistrationError> {
    let password_hash = hash_password(registration.password).await?;
    store
        .register(&registration.email, &password_hash, deadline)
        .await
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

    #[test]
    fn rejects_invalid_email_addresses() {
        for email in [
            "one",
            "@example.test",
            "a@b@c",
            ".a@example.test",
            "a..b@example.test",
            "a@bad-.test",
            "a@bad..test",
            "a@bad_domain",
            "識別@example.test",
            "a@c.例",
            "a b@example.test",
        ] {
            assert!(!valid_email(email), "{email}");
        }
        let email = format!(
            "{}@{}.{}.{}.abc",
            "a".repeat(64),
            "b".repeat(63),
            "c".repeat(63),
            "d".repeat(57)
        );
        assert_eq!(email.len(), 254);
        assert!(valid_email(&email));
        assert!(!valid_email(&format!("{email}d")));
    }

    #[test]
    fn password_limits_count_unicode_characters() {
        for (count, accepted) in [(14, false), (15, true), (128, true), (129, false)] {
            let input = Registration::new("test@example.test", "🪴".repeat(count));
            assert_eq!(input.is_ok(), accepted);
        }
    }

    #[tokio::test]
    async fn failed_registration_port_is_returned_after_hashing() {
        struct FailingStore;
        impl RegistrationStore for FailingStore {
            async fn register(
                &self,
                email: &str,
                password_hash: &str,
                _deadline: Instant,
            ) -> Result<User, RegistrationError> {
                assert_eq!(email, "test@example.test");
                assert_eq!(password_hash, "prepared hash");
                Err(RegistrationError::Unavailable)
            }
        }

        let input = Registration::new(" Test@EXAMPLE.TEST ", " whitespace kept ".into())
            .ok()
            .expect("valid registration");
        let result = register(
            &FailingStore,
            async |password| {
                assert_eq!(password, " whitespace kept ");
                Ok("prepared hash".into())
            },
            input,
            Instant::now(),
        )
        .await;
        assert!(matches!(result, Err(RegistrationError::Unavailable)));
    }
}
