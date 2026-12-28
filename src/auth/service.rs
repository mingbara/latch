//! Registration orchestration and its atomic persistence contract.

use std::{future::Future, time::Instant};

use super::{error::RegistrationError, model::Registration};
use crate::users::User;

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
