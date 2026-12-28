//! Bounded Argon2id password hashing on Tokio blocking workers.

use std::{sync::Arc, time::Instant};

use argon2::{Algorithm, Argon2, Params, PasswordHasher as _, Version, password_hash::SaltString};
use rand_core::{OsRng, RngCore};
use tokio::{sync::Semaphore, task::spawn_blocking};

use super::error::RegistrationError;

/// Limits the number of queued and running password hashes across requests.
#[derive(Clone)]
pub(crate) struct PasswordHasher {
    /// The shared permits held until the blocking tasks finish.
    slots: Arc<Semaphore>,
}

/// Manages hashing capacity and runs password hashing off the async executor.
impl PasswordHasher {
    /// Creates a hasher with the configured number of concurrent slots.
    ///
    /// # Panics
    ///
    /// Panics if the slot count exceeds Tokio’s semaphore limit.
    pub(crate) fn new(concurrency: usize) -> Self {
        Self {
            slots: Arc::new(Semaphore::new(concurrency)),
        }
    }

    /// Hashes the original password on a blocking worker and returns its PHC string.
    ///
    /// The worker owns its permit. If the request times out, the running hash
    /// still counts toward the concurrency limit until the worker finishes.
    ///
    /// # Errors
    ///
    /// Returns a capacity error when no slot is available, or a hashing error if
    /// salt generation, Argon2id, or the blocking task fails.
    pub(super) async fn hash(&self, password: String) -> Result<String, RegistrationError> {
        let permit = self
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| RegistrationError::HashCapacity)?;
        let span = tracing::Span::current();
        let queued_at = Instant::now();
        let result = spawn_blocking(move || {
            // A canceled HTTP future cannot stop blocking work or release its slot.
            let _permit = permit;
            span.in_scope(|| {
                let started = Instant::now();
                let result = hash_password(&password);
                tracing::info!(
                    operation = "hash_password",
                    queue_duration_ms = (started - queued_at).as_millis() as u64,
                    duration_ms = started.elapsed().as_millis() as u64,
                    outcome = if result.is_ok() { "success" } else { "failure" },
                    "password hash completed"
                );
                result
            })
        })
        .await;

        match result {
            Ok(result) => result,
            Err(_) => Err(RegistrationError::HashFailed),
        }
    }
}

/// Hashes the password with Argon2id and a fresh 16-byte salt from the OS.
///
/// # Errors
///
/// Returns a hashing error if salt generation, salt encoding, or Argon2id fails.
fn hash_password(password: &str) -> Result<String, RegistrationError> {
    let mut salt = [0_u8; 16];
    OsRng
        .try_fill_bytes(&mut salt)
        .map_err(|_| RegistrationError::HashFailed)?;
    let salt = SaltString::encode_b64(&salt).map_err(|_| RegistrationError::HashFailed)?;
    let params = Params::new(19_456, 2, 1, None).map_err(|_| RegistrationError::HashFailed)?;
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| RegistrationError::HashFailed)
}

#[cfg(test)]
mod tests {
    //! Check encoded hash parameters, salt freshness, and capacity limits.

    use super::*;
    use argon2::{PasswordHash, PasswordVerifier};

    #[test]
    fn hashes_use_argon2id_parameters_and_distinct_salts() {
        let password = " whitespace and 中文 kept ";
        let first = hash_password(password).ok().expect("hash password");
        let second = hash_password(password).ok().expect("hash password");
        let first = PasswordHash::new(&first).expect("valid PHC");
        let second = PasswordHash::new(&second).expect("valid PHC");
        assert_eq!(first.algorithm.as_str(), "argon2id");
        assert_eq!(first.version, Some(19));
        assert_eq!(first.params.get_decimal("m"), Some(19_456));
        assert_eq!(first.params.get_decimal("t"), Some(2));
        assert_eq!(first.params.get_decimal("p"), Some(1));
        assert_ne!(first.salt, second.salt);
        Argon2::default()
            .verify_password(password.as_bytes(), &first)
            .expect("original password");
        assert!(
            Argon2::default()
                .verify_password(password.trim().as_bytes(), &first)
                .is_err()
        );
    }

    #[tokio::test]
    async fn saturation_refuses_additional_hash_work() {
        let hasher = PasswordHasher::new(1);
        let _held = hasher.slots.acquire().await.expect("permit");
        let result = hasher.hash("test password characters".into()).await;
        assert!(matches!(result, Err(RegistrationError::HashCapacity)));
    }
}
