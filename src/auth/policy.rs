//! Pure validation and normalization rules for account credentials.

/// Canonicalizes an email for account lookup, registration, and rate limiting.
pub(super) fn normalize_email(email: &str) -> String {
    email.trim().to_ascii_lowercase()
}

/// Checks the syntax and length of a trimmed ASCII email address.
pub(super) fn valid_email(email: &str) -> bool {
    /// ASCII punctuation allowed inside a dot-separated local part atom.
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

/// Accepts passwords containing 15 to 128 Unicode scalar values, including whitespace.
pub(super) fn valid_password(password: &str) -> bool {
    (15..=128).contains(&password.chars().count())
}

#[cfg(test)]
mod tests {
    //! Exercise email syntax and Unicode password length boundaries.

    use super::*;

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
            assert_eq!(valid_password(&"🪴".repeat(count)), accepted);
        }
    }
}
