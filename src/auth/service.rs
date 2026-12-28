//! Account authentication orchestration and narrow persistence contracts.

use std::{future::Future, time::Instant};

use super::{
    error::{AuthError, RegistrationError},
    model::{Me, Registration},
    password::PasswordHasher,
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
    hash_password: impl AsyncFnOnce(String) -> Result<String, RegistrationError>,
    registration: Registration,
    deadline: Instant,
) -> Result<User, RegistrationError> {
    let (email, password) = registration.into_parts();
    let password_hash = hash_password(password).await?;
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
    password_hasher: &PasswordHasher,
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
    let verified = password_hasher.verify(password, hash).await?;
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
    password_hasher: &PasswordHasher,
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
    if !password_hasher.verify(current_password, Some(hash)).await? {
        return Err(AuthError::WrongPassword);
    }
    let replacement = password_hasher.hash_new(new_password).await?;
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
