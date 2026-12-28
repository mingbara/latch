use std::{future::Future, time::Duration};

use sqlx::PgPool;
use tokio::time::{Instant, sleep_until, timeout_at};
use uuid::Uuid;

use crate::{
    roles,
    users::{self, User},
};

use super::{error::RegistrationError, service::RegistrationStore};

const MAX_RETRIES: u32 = 2;

#[derive(Clone)]
pub(crate) struct PgRegistration(pub(crate) PgPool);

impl RegistrationStore for PgRegistration {
    async fn register(
        &self,
        email: &str,
        password_hash: &str,
        deadline: std::time::Instant,
    ) -> Result<User, RegistrationError> {
        let deadline = Instant::from_std(deadline);
        let user_id = Uuid::new_v4();
        retry_registration(deadline, || {
            self.register_once(user_id, email, password_hash, deadline)
        })
        .await
    }
}

enum AttemptError {
    RolledBack,
    Rejected(RegistrationError),
}

impl PgRegistration {
    async fn register_once(
        &self,
        user_id: Uuid,
        email: &str,
        password_hash: &str,
        deadline: Instant,
    ) -> Result<User, AttemptError> {
        let unavailable = || AttemptError::Rejected(RegistrationError::Unavailable);
        let mut tx = timeout_at(deadline, self.0.begin())
            .await
            .map_err(|_| unavailable())?
            .map_err(|_| unavailable())?;

        let write = timeout_at(deadline, async {
            let Some(user) = users::insert(&mut tx, user_id, email, password_hash).await? else {
                return Ok(None);
            };
            roles::assign_default_role(&mut tx, user.id).await?;
            Ok::<_, sqlx::Error>(Some(user))
        })
        .await
        .map_err(|_| unavailable())?;

        match write {
            Ok(Some(user)) => {
                if Instant::now() >= deadline {
                    return Err(unavailable());
                }
                match timeout_at(deadline, tx.commit()).await {
                    Ok(Ok(())) => Ok(user),
                    Ok(Err(error)) => Err(commit_failure(&error)),
                    Err(_) => Err(AttemptError::Rejected(RegistrationError::OutcomeUnknown)),
                }
            }
            Ok(None) => Err(AttemptError::Rejected(RegistrationError::EmailConflict)),
            Err(error) => {
                let code = error.as_database_error().and_then(|error| error.code());
                if retryable(code.as_deref())
                    && matches!(timeout_at(deadline, tx.rollback()).await, Ok(Ok(())))
                {
                    return Err(AttemptError::RolledBack);
                }
                Err(unavailable())
            }
        }
    }
}

fn commit_failure(error: &sqlx::Error) -> AttemptError {
    let code = error.as_database_error().and_then(|error| error.code());
    match code.as_deref() {
        code if retryable(code) => AttemptError::RolledBack,
        // Constraint failures and known invalid transaction states reject COMMIT.
        Some(code) if code.starts_with("23") || code.starts_with("25") => {
            AttemptError::Rejected(RegistrationError::Unavailable)
        }
        _ => AttemptError::Rejected(RegistrationError::OutcomeUnknown),
    }
}

fn retryable(code: Option<&str>) -> bool {
    matches!(code, Some("40001" | "40P01"))
}

async fn retry_registration<Fut>(
    deadline: Instant,
    mut attempt: impl FnMut() -> Fut,
) -> Result<User, RegistrationError>
where
    Fut: Future<Output = Result<User, AttemptError>>,
{
    let started = Instant::now();
    let mut retry_count = 0;
    let result = loop {
        if Instant::now() >= deadline {
            break Err(RegistrationError::Unavailable);
        }

        match attempt().await {
            Ok(user) => break Ok(user),
            Err(AttemptError::Rejected(error)) => break Err(error),
            Err(AttemptError::RolledBack) if retry_count < MAX_RETRIES => {
                let base_ms = 10u64 << retry_count;
                let jitter_ms = u64::from(Uuid::new_v4().as_bytes()[0]) % base_ms;
                let wake_at = Instant::now() + Duration::from_millis(base_ms + jitter_ms);
                if wake_at >= deadline {
                    break Err(RegistrationError::Unavailable);
                }
                sleep_until(wake_at).await;
                retry_count += 1;
            }
            Err(AttemptError::RolledBack) => break Err(RegistrationError::Unavailable),
        }
    };

    let duration_ms = started.elapsed().as_millis() as u64;
    if matches!(result, Err(RegistrationError::OutcomeUnknown)) {
        tracing::warn!(
            operation = "register",
            outcome = "outcome_unknown",
            error_code = "outcome_unknown",
            duration_ms,
            retry_count,
            "could not confirm registration commit"
        );
    } else {
        tracing::info!(
            operation = "register",
            outcome = if result.is_ok() { "success" } else { "failure" },
            duration_ms,
            retry_count,
            "registration transaction completed"
        );
    }
    result
}

#[cfg(test)]
mod tests {
    use std::future::ready;

    use super::*;

    #[tokio::test]
    async fn an_unconfirmed_commit_is_never_replayed() {
        let mut attempts = 0;
        let result = retry_registration(Instant::now() + Duration::from_secs(1), || {
            attempts += 1;
            let disconnect = sqlx::Error::Io(std::io::ErrorKind::ConnectionReset.into());
            ready(Err(commit_failure(&disconnect)))
        })
        .await;
        assert!(matches!(result, Err(RegistrationError::OutcomeUnknown)));
        assert_eq!(attempts, 1);
    }
}
