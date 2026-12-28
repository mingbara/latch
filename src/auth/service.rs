use std::{future::Future, time::Instant};

use super::{error::RegistrationError, model::Registration};
use crate::users::User;

pub(crate) trait RegistrationStore {
    fn register(
        &self,
        email: &str,
        password_hash: &str,
        deadline: Instant,
    ) -> impl Future<Output = Result<User, RegistrationError>> + Send;
}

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
    use super::*;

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
