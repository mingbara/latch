//! Bounded Argon2id password hashing and verification on Tokio blocking workers.
//!
//! Worker events share the request span and record capacity, timing, and outcome.

use std::{sync::Arc, time::Instant};

use argon2::{
    Algorithm, Argon2, Params, PasswordHash, PasswordHasher as _, PasswordVerifier as _, Version,
    password_hash::{Error as PhcError, SaltString},
};
use rand_core::{OsRng, RngCore};
use tokio::{sync::Semaphore, task::spawn_blocking};

use super::error::{PasswordError, RegistrationError};

/// The cost settings used for new hashes and the precomputed dummy hash.
const MEMORY_KIB: u32 = 19_456;
/// The number of passes used for new password hashes.
const PASSES: u32 = 2;
/// The number of Argon2 lanes used for new password hashes.
const LANES: u32 = 1;

/// A precomputed PHC string used to verify unknown accounts at the normal cost.
const DUMMY_HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$9wpmmgSZNTWB68OY4z90ig$NYA5kpLnWyc2ExYNrBNARRwLwycnGGdkC5f7lYM80eU";

/// Limits queued and running password operations across all authentication requests.
#[derive(Clone)]
pub(crate) struct PasswordHasher {
    /// The shared permits held until the blocking tasks finish.
    slots: Arc<Semaphore>,
    /// The configured number of queued and running jobs permitted together.
    concurrency: usize,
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
            concurrency,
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
        self.hash_new(password).await.map_err(Into::into)
    }

    /// Hashes a new password using the common bounded worker pool.
    pub(super) async fn hash_new(&self, password: String) -> Result<String, PasswordError> {
        self.run("hash_password", move || hash_password(&password))
            .await
    }

    /// Verifies the exact password against the stored PHC string, or the dummy hash.
    ///
    /// # Errors
    ///
    /// Returns a worker capacity error or reports hashing and malformed PHC failures.
    pub(super) async fn verify(
        &self,
        password: String,
        password_hash: Option<String>,
    ) -> Result<bool, PasswordError> {
        self.run("verify_password", move || {
            verify_password(&password, password_hash.as_deref().unwrap_or(DUMMY_HASH))
        })
        .await
    }

    /// Runs a password operation with a permit held for the life of the blocking task.
    ///
    /// Reports a snapshot of occupied slots and the time spent waiting for a
    /// blocking worker. Admission uses an immediate permit check.
    ///
    /// # Errors
    ///
    /// Returns a capacity error for rejected jobs and propagates worker failures.
    async fn run<T: Send + 'static>(
        &self,
        operation: &'static str,
        work: impl FnOnce() -> Result<T, PasswordError> + Send + 'static,
    ) -> Result<T, PasswordError> {
        let Ok(permit) = self.slots.clone().try_acquire_owned() else {
            tracing::warn!(
                operation,
                concurrency_limit = self.concurrency,
                outcome = "rejected",
                error_code = "capacity_unavailable",
                "password operation rejected"
            );
            return Err(PasswordError::Capacity);
        };
        let span = tracing::Span::current();
        let concurrency_limit = self.concurrency;
        let queued_at = Instant::now();
        spawn_blocking(move || {
            // A canceled HTTP future cannot stop blocking work or release its slot.
            span.in_scope(|| {
                let started = Instant::now();
                let in_flight = concurrency_limit - permit.semaphore().available_permits();
                let result = work();
                tracing::info!(
                    operation,
                    concurrency_limit,
                    in_flight,
                    queue_duration_ms = (started - queued_at).as_millis() as u64,
                    duration_ms = started.elapsed().as_millis() as u64,
                    outcome = if result.is_ok() { "success" } else { "failure" },
                    "password operation completed"
                );
                result
            })
        })
        .await
        .map_err(|_| PasswordError::Failed)?
    }
}

/// Hashes the password with Argon2id and a fresh 16-byte salt from the OS.
///
/// # Errors
///
/// Returns a hashing error if salt generation, salt encoding, or Argon2id fails.
fn hash_password(password: &str) -> Result<String, PasswordError> {
    let mut salt = [0_u8; 16];
    OsRng
        .try_fill_bytes(&mut salt)
        .map_err(|_| PasswordError::Failed)?;
    let salt = SaltString::encode_b64(&salt).map_err(|_| PasswordError::Failed)?;
    let params = Params::new(MEMORY_KIB, PASSES, LANES, None).map_err(|_| PasswordError::Failed)?;
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| PasswordError::Failed)
}

/// Checks a PHC hash with the resource cost supported by this deployment.
///
/// A password mismatch is an ordinary negative result. Malformed hashes or
/// parameter sets outside the supported cost are credential storage failures.
fn verify_password(password: &str, phc: &str) -> Result<bool, PasswordError> {
    let hash = PasswordHash::new(phc).map_err(|_| PasswordError::Failed)?;
    if hash.algorithm.as_str() != "argon2id"
        || hash.version != Some(19)
        || hash.params.get_decimal("m") != Some(MEMORY_KIB)
        || hash.params.get_decimal("t") != Some(PASSES)
        || hash.params.get_decimal("p") != Some(LANES)
        || hash.salt.is_none()
        || hash.hash.is_none()
    {
        return Err(PasswordError::Failed);
    }
    match Argon2::default().verify_password(password.as_bytes(), &hash) {
        Ok(()) => Ok(true),
        Err(PhcError::Password) => Ok(false),
        Err(_) => Err(PasswordError::Failed),
    }
}

#[cfg(test)]
mod tests {
    //! Check hash parameters, fresh salts, and worker capacity across cancellation.

    use super::*;

    #[test]
    fn hashes_use_argon2id_parameters_and_distinct_salts() {
        let password = " whitespace and 中文 kept ";
        let first = hash_password(password).expect("hash password");
        let second = hash_password(password).expect("hash password");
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
    async fn verification_uses_exact_password_and_valid_dummy_parameters() {
        let hasher = PasswordHasher::new(1);
        let password = "  test 中文 password  ";
        let hash = hasher.hash(password.into()).await.expect("valid hash");
        assert!(
            hasher
                .verify(password.into(), Some(hash.clone()))
                .await
                .expect("verification")
        );
        assert!(
            !hasher
                .verify(password.trim().into(), Some(hash))
                .await
                .expect("verification")
        );
        assert!(
            !hasher
                .verify(password.into(), None)
                .await
                .expect("dummy verification")
        );
    }

    #[tokio::test]
    async fn saturation_refuses_additional_hash_work() {
        let hasher = PasswordHasher::new(1);
        let _held = hasher.slots.acquire().await.expect("permit");
        let result = hasher.hash("test password characters".into()).await;
        assert!(matches!(result, Err(RegistrationError::HashCapacity)));
        let result = hasher.verify("test password characters".into(), None).await;
        assert!(matches!(result, Err(PasswordError::Capacity)));
    }

    #[tokio::test]
    async fn dropping_request_keeps_worker_slot_until_completion() {
        let hasher = PasswordHasher::new(1);
        let (started, worker_started) = tokio::sync::oneshot::channel();
        let (finish, worker_can_finish) = std::sync::mpsc::channel();
        let mut pending = Box::pin(hasher.run("test_password_work", move || {
            started.send(()).expect("request still polling");
            worker_can_finish.recv().expect("release worker");
            Ok(())
        }));
        tokio::select! {
            started = worker_started => started.expect("worker started"),
            result = &mut pending => panic!("worker finished early: {result:?}"),
        }
        drop(pending);

        let result: Result<(), PasswordError> = hasher
            .run("test_password_work", || {
                panic!("saturated worker must not run")
            })
            .await;
        assert!(matches!(result, Err(PasswordError::Capacity)));

        finish.send(()).expect("worker still running");
        let _recovered =
            tokio::time::timeout(std::time::Duration::from_secs(5), hasher.slots.acquire())
                .await
                .expect("worker released its slot")
                .expect("slot recovered");
    }
}
