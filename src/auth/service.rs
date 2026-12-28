//! Account authentication orchestration and narrow persistence contracts.

use std::{future::Future, time::Instant};

use super::{
    error::{AuthError, PasswordError, RegistrationError},
    model::{Me, Registration},
    policy,
};
use crate::users::{Credentials, User};
use uuid::Uuid;

/// The persistence contract for creating an account with its default role.
pub(crate) trait RegistrationStore {
    /// Persists the normalized email and prepared password hash before the deadline.
    ///
    /// A successful result confirms that both account and role assignment committed.
    ///
    /// # Errors
    ///
    /// Reports email conflicts, failures to persist, and unconfirmed commit outcomes.
    fn register(
        &self,
        email: &str,
        password_hash: &str,
        deadline: Instant,
    ) -> impl Future<Output = Result<User, RegistrationError>> + Send;
}

/// Hashes the password before invoking the atomic registration port.
///
/// Hashing runs once, outside the transaction. The [`RegistrationStore`] receives
/// only the hash and can reuse it if the database confirms a retryable rollback.
///
/// # Errors
///
/// Propagates failures from either password hashing or account persistence.
pub(super) async fn register(
    store: &impl RegistrationStore,
    password_worker: &impl HashPassword,
    registration: Registration,
    deadline: Instant,
) -> Result<User, RegistrationError> {
    let (email, password) = registration.into_parts();
    let password_hash = password_worker.hash_new(password).await?;
    store.register(&email, &password_hash, deadline).await
}

/// Looks up the minimum account snapshot needed to verify a login password.
pub(super) trait LoginStore {
    /// Reads credentials for the normalized email, including inactive accounts.
    fn credentials(
        &self,
        email: &str,
    ) -> impl Future<Output = Result<Option<Credentials>, AuthError>> + Send;
}

/// Checks current account state without loading a user profile or password.
pub(crate) trait IdentityStore {
    /// Indicates whether the account remains active at the authenticated version.
    fn is_current(
        &self,
        user_id: Uuid,
        auth_version: i64,
    ) -> impl Future<Output = Result<bool, AuthError>> + Send;
}

/// Reads the public account and its effective authorization for self-service responses.
pub(super) trait MeStore {
    /// Returns a current projection only for an active account at this version.
    fn me(
        &self,
        user_id: Uuid,
        auth_version: i64,
    ) -> impl Future<Output = Result<Option<Me>, AuthError>> + Send;
}

/// Reads the credential and atomically replaces it if the account version still matches.
pub(super) trait PasswordStore {
    /// Returns the password hash only for an active account at this version.
    fn active_password_hash(
        &self,
        user_id: Uuid,
        auth_version: i64,
    ) -> impl Future<Output = Result<Option<String>, AuthError>> + Send;

    /// Updates the hash and increments the version in the same commit.
    ///
    /// Returns false if the active account version no longer matches.
    fn replace_password(
        &self,
        user_id: Uuid,
        auth_version: i64,
        password_hash: &str,
        deadline: Instant,
    ) -> impl Future<Output = Result<bool, AuthError>> + Send;
}

/// Verifies a supplied password using the stored credential or equivalent dummy work.
pub(super) trait VerifyPassword {
    /// Returns a match decision while propagating worker and credential failures.
    fn verify(
        &self,
        password: String,
        password_hash: Option<String>,
    ) -> impl Future<Output = Result<bool, PasswordError>> + Send;
}

/// Prepares a replacement password hash for persistence.
pub(super) trait HashPassword {
    /// Produces a fresh encoded credential or returns a worker failure.
    fn hash_new(
        &self,
        password: String,
    ) -> impl Future<Output = Result<String, PasswordError>> + Send;
}

/// Verifies a normalized login email and password and rechecks active account state after hashing.
///
/// A nonexistent email and a password mismatch fail through the same bounded
/// verifier. The final projection verifies the version and active flag in one read.
///
/// # Errors
///
/// Returns an unauthenticated error for invalid credentials or a stale account,
/// and propagates storage and password worker failures.
pub(super) async fn login(
    store: &(impl LoginStore + MeStore),
    password_worker: &impl VerifyPassword,
    email: &str,
    password: String,
) -> Result<(Me, i64), AuthError> {
    let credentials = store.credentials(email).await?;
    let (account, hash) = match credentials {
        Some(credentials) => (
            Some((credentials.user_id, credentials.auth_version)),
            Some(credentials.password_hash),
        ),
        None => (None, None),
    };
    let verified = password_worker.verify(password, hash).await?;
    let (user_id, auth_version) = account
        .filter(|_| verified)
        .ok_or(AuthError::Unauthenticated)?;
    let projection = me(store, user_id, auth_version).await?;
    Ok((projection, auth_version))
}

/// Confirms that the authenticated account is still active with the same version.
///
/// # Errors
///
/// Rejects a missing, inactive, or changed account and propagates storage failures.
pub(crate) async fn check_identity(
    store: &impl IdentityStore,
    user_id: Uuid,
    auth_version: i64,
) -> Result<(), AuthError> {
    if store.is_current(user_id, auth_version).await? {
        Ok(())
    } else {
        Err(AuthError::Unauthenticated)
    }
}

/// Reads the current self-service profile with effective roles and permissions.
///
/// # Errors
///
/// Rejects identity changes after the request began and propagates storage failures.
pub(super) async fn me(
    store: &impl MeStore,
    user_id: Uuid,
    auth_version: i64,
) -> Result<Me, AuthError> {
    store
        .me(user_id, auth_version)
        .await?
        .ok_or(AuthError::Unauthenticated)
}

/// Checks the current credential and updates it using a version-conditional write.
///
/// Password work completes before the adapter begins the write transaction.
///
/// # Errors
///
/// Returns validation, authentication, password, or version conflicts and
/// propagates password worker and storage failures.
pub(super) async fn change_password(
    store: &impl PasswordStore,
    password_worker: &(impl VerifyPassword + HashPassword),
    user_id: Uuid,
    auth_version: i64,
    current_password: String,
    new_password: String,
    deadline: Instant,
) -> Result<(), AuthError> {
    if !policy::valid_password(&new_password) {
        return Err(AuthError::InvalidPassword);
    }
    let hash = store
        .active_password_hash(user_id, auth_version)
        .await?
        .ok_or(AuthError::Unauthenticated)?;
    if !password_worker.verify(current_password, Some(hash)).await? {
        return Err(AuthError::WrongPassword);
    }
    let replacement = password_worker.hash_new(new_password).await?;
    if store
        .replace_password(user_id, auth_version, &replacement, deadline)
        .await?
    {
        Ok(())
    } else {
        Err(AuthError::VersionConflict)
    }
}

#[cfg(test)]
mod tests {
    //! Exercise service ordering and error propagation without PostgreSQL.

    use super::*;

    /// Simulates an unavailable password worker for a missing account.
    struct UnavailableVerifier;

    /// Reports capacity failure after checking that dummy work was requested.
    impl VerifyPassword for UnavailableVerifier {
        /// Requires the original password and no stored credential.
        async fn verify(
            &self,
            password: String,
            password_hash: Option<String>,
        ) -> Result<bool, PasswordError> {
            assert_eq!(password, " original password ");
            assert!(password_hash.is_none());
            Err(PasswordError::Capacity)
        }
    }

    /// Supplies the empty credential snapshot of an unknown email.
    struct UnknownAccount;

    /// Looks up the test email without opening a connection.
    impl LoginStore for UnknownAccount {
        /// Reports that the normalized email has no stored credential.
        async fn credentials(&self, email: &str) -> Result<Option<Credentials>, AuthError> {
            assert_eq!(email, "unknown@example.test");
            Ok(None)
        }
    }

    /// Rejects projection reads if login proceeds after failed verification.
    impl MeStore for UnknownAccount {
        /// Panics if the service attempts to load the profile of a missing account.
        async fn me(&self, _user_id: Uuid, _auth_version: i64) -> Result<Option<Me>, AuthError> {
            panic!("failed verification must stop login");
        }
    }

    #[tokio::test]
    async fn unknown_email_requests_dummy_work_and_propagates_capacity_failure() {
        let result = login(
            &UnknownAccount,
            &UnavailableVerifier,
            "unknown@example.test",
            " original password ".into(),
        )
        .await;
        assert!(matches!(result, Err(AuthError::HashCapacity)));
    }

    /// Simulates successful verification followed by a hashing error.
    struct FailingHasher;

    /// Verifies the credential supplied by the storage fake.
    impl VerifyPassword for FailingHasher {
        /// Checks that both the original input and the stored hash reach the worker.
        async fn verify(
            &self,
            password: String,
            password_hash: Option<String>,
        ) -> Result<bool, PasswordError> {
            assert_eq!(password, " original password ");
            assert_eq!(password_hash.as_deref(), Some("stored hash"));
            Ok(true)
        }
    }

    /// Fails the hash for an otherwise valid replacement.
    impl HashPassword for FailingHasher {
        /// Checks the replacement retains its whitespace before simulating failure.
        async fn hash_new(&self, password: String) -> Result<String, PasswordError> {
            assert_eq!(password, " replacement password ");
            Err(PasswordError::Failed)
        }
    }

    /// Provides the existing credential and detects unexpected writes.
    struct ReadOnlyPasswordStore;

    /// Permits only the credential read that precedes password work.
    impl PasswordStore for ReadOnlyPasswordStore {
        /// Checks the account and version, then returns its test credential.
        async fn active_password_hash(
            &self,
            user_id: Uuid,
            auth_version: i64,
        ) -> Result<Option<String>, AuthError> {
            assert_eq!(user_id, Uuid::from_u128(42));
            assert_eq!(auth_version, 3);
            Ok(Some("stored hash".into()))
        }

        /// Panics if the service attempts to write after failed password work.
        async fn replace_password(
            &self,
            _user_id: Uuid,
            _auth_version: i64,
            _password_hash: &str,
            _deadline: Instant,
        ) -> Result<bool, AuthError> {
            panic!("failed password work must stop the update");
        }
    }

    #[tokio::test]
    async fn replacement_hash_failure_stops_before_the_password_write() {
        let result = change_password(
            &ReadOnlyPasswordStore,
            &FailingHasher,
            Uuid::from_u128(42),
            3,
            " original password ".into(),
            " replacement password ".into(),
            Instant::now(),
        )
        .await;
        assert!(matches!(result, Err(AuthError::HashFailed)));
    }

    /// Supplies a prepared registration hash without running a blocking worker.
    struct RegistrationHasher;

    /// Hashes the exact password received by the registration service.
    impl HashPassword for RegistrationHasher {
        /// Checks that registration preserved the input whitespace.
        async fn hash_new(&self, password: String) -> Result<String, PasswordError> {
            assert_eq!(password, " whitespace kept ");
            Ok("prepared hash".into())
        }
    }

    #[tokio::test]
    async fn failed_registration_port_is_returned_after_hashing() {
        /// Simulates unavailable storage after successful password hashing.
        struct FailingStore;
        /// Checks the service's inputs to persistence without opening a connection.
        impl RegistrationStore for FailingStore {
            /// Verifies the normalized email and prepared hash, then fails the write.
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
        let result = register(&FailingStore, &RegistrationHasher, input, Instant::now()).await;
        assert!(matches!(result, Err(RegistrationError::Unavailable)));
    }
}
