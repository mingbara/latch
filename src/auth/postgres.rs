//! PostgreSQL persistence for account authentication use cases.

use std::{future::Future, time::Duration};

use sqlx::PgPool;
use tokio::time::{Instant, sleep_until, timeout_at};
use uuid::Uuid;

use crate::{
    roles,
    users::{self, Credentials, User},
};

use super::{
    error::{AuthError, RegistrationError},
    model::Me,
    service::{IdentityStore, LoginStore, MeStore, PasswordStore, RegistrationStore},
};

/// The number of additional attempts allowed after a confirmed abort.
const MAX_RETRIES: u32 = 2;

/// Implements account authentication contracts using a shared PostgreSQL pool.
#[derive(Clone)]
pub(crate) struct PgRegistration(
    /// The pool used to query accounts and begin write transactions.
    pub(crate) PgPool,
);

/// Persists accounts and their default role in the same transaction.
impl RegistrationStore for PgRegistration {
    /// Assigns an account UUID and reuses it for any permitted transaction retries.
    ///
    /// # Errors
    ///
    /// Reports an email conflict, an unavailable database operation, or an unconfirmed commit.
    async fn register(
        &self,
        email: &str,
        password_hash: &str,
        deadline: std::time::Instant,
    ) -> Result<User, RegistrationError> {
        let deadline = Instant::from_std(deadline);
        let user_id = Uuid::new_v4();
        retry_write("register", deadline, || {
            self.register_once(user_id, email, password_hash, deadline)
        })
        .await
        .map_err(|err| match err {
            WriteError::Unavailable => RegistrationError::Unavailable,
            WriteError::OutcomeUnknown => RegistrationError::OutcomeUnknown,
        })?
        .ok_or(RegistrationError::EmailConflict)
    }
}

/// Terminal persistence failures shared by account writes.
enum WriteError {
    /// The write failed before commit or was aborted.
    Unavailable,
    /// The database did not confirm whether the commit succeeded.
    OutcomeUnknown,
}

/// The outcome of a failed transaction attempt and whether it permits a retry.
enum AttemptError {
    /// PostgreSQL aborted the transaction with a retryable error.
    RolledBack,
    /// A terminal error for this account write.
    Rejected(
        /// The error returned without replaying the operation.
        WriteError,
    ),
}

/// Executes an individual registration transaction.
impl PgRegistration {
    /// Insert and assign the default role before commit. A conflict returns no user.
    ///
    /// # Errors
    ///
    /// Reports a confirmed retryable abort, a storage failure,
    /// or an unconfirmed commit.
    async fn register_once(
        &self,
        user_id: Uuid,
        email: &str,
        password_hash: &str,
        deadline: Instant,
    ) -> Result<Option<User>, AttemptError> {
        let unavailable = || AttemptError::Rejected(WriteError::Unavailable);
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

        finish_write(tx, write, deadline).await
    }
}

/// Commit only successful changes and confirm rollback before allowing a retry.
async fn finish_write<T>(
    tx: sqlx::Transaction<'_, sqlx::Postgres>,
    write: Result<Option<T>, sqlx::Error>,
    deadline: Instant,
) -> Result<Option<T>, AttemptError> {
    let unavailable = || AttemptError::Rejected(WriteError::Unavailable);
    match write {
        Ok(Some(user)) => {
            if Instant::now() >= deadline {
                return Err(unavailable());
            }
            match timeout_at(deadline, tx.commit()).await {
                Ok(Ok(())) => Ok(Some(user)),
                Ok(Err(error)) => Err(commit_failure(&error)),
                Err(_) => Err(AttemptError::Rejected(WriteError::OutcomeUnknown)),
            }
        }
        Ok(None) => Ok(None),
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

/// Classifies commit errors according to whether PostgreSQL confirmed the outcome.
///
/// A connection failure can occur after the server commits. Treat that outcome
/// as [`WriteError::OutcomeUnknown`] so the retry loop does not replay the write.
fn commit_failure(error: &sqlx::Error) -> AttemptError {
    let code = error.as_database_error().and_then(|error| error.code());
    match code.as_deref() {
        code if retryable(code) => AttemptError::RolledBack,
        // Constraint failures and known invalid transaction states reject COMMIT.
        Some(code) if code.starts_with("23") || code.starts_with("25") => {
            AttemptError::Rejected(WriteError::Unavailable)
        }
        _ => AttemptError::Rejected(WriteError::OutcomeUnknown),
    }
}

/// Recognizes PostgreSQL serialization failure and deadlock SQLSTATEs.
fn retryable(code: Option<&str>) -> bool {
    matches!(code, Some("40001" | "40P01"))
}

/// Applies bounded backoff with jitter to confirmed retryable transaction aborts.
///
/// The first attempt and every retry share the same deadline. The final
/// trace records the total duration and retry count without credential data.
///
/// # Errors
///
/// Returns the terminal write error or an unavailable error when the
/// retry limit or deadline is reached.
async fn retry_write<T, Fut>(
    operation: &'static str,
    deadline: Instant,
    mut attempt: impl FnMut() -> Fut,
) -> Result<T, WriteError>
where
    Fut: Future<Output = Result<T, AttemptError>>,
{
    let started = Instant::now();
    let mut retry_count = 0;
    let result = loop {
        if Instant::now() >= deadline {
            break Err(WriteError::Unavailable);
        }

        match attempt().await {
            Ok(user) => break Ok(user),
            Err(AttemptError::Rejected(error)) => break Err(error),
            Err(AttemptError::RolledBack) if retry_count < MAX_RETRIES => {
                let base_ms = 10u64 << retry_count;
                let jitter_ms = u64::from(Uuid::new_v4().as_bytes()[0]) % base_ms;
                let wake_at = Instant::now() + Duration::from_millis(base_ms + jitter_ms);
                if wake_at >= deadline {
                    break Err(WriteError::Unavailable);
                }
                sleep_until(wake_at).await;
                retry_count += 1;
            }
            Err(AttemptError::RolledBack) => break Err(WriteError::Unavailable),
        }
    };

    let duration_ms = started.elapsed().as_millis() as u64;
    if matches!(result, Err(WriteError::OutcomeUnknown)) {
        tracing::warn!(
            operation,
            outcome = "outcome_unknown",
            error_code = "outcome_unknown",
            duration_ms,
            retry_count,
            "could not confirm account commit"
        );
    } else {
        tracing::info!(
            operation,
            outcome = if result.is_ok() { "success" } else { "failure" },
            duration_ms,
            retry_count,
            "account transaction completed"
        );
    }
    result
}

/// Reads the login credential snapshot from the users module.
impl LoginStore for PgRegistration {
    async fn credentials(&self, email: &str) -> Result<Option<Credentials>, AuthError> {
        users::credentials(&self.0, email)
            .await
            .map_err(|_| AuthError::Unavailable)
    }
}

/// Checks current identity through the users module.
impl IdentityStore for PgRegistration {
    async fn is_current(&self, user_id: Uuid, auth_version: i64) -> Result<bool, AuthError> {
        users::is_current(&self.0, user_id, auth_version)
            .await
            .map_err(|_| AuthError::Unavailable)
    }
}

/// Reads the account and its effective authorization in one PostgreSQL snapshot.
impl MeStore for PgRegistration {
    async fn me(&self, user_id: Uuid, auth_version: i64) -> Result<Option<Me>, AuthError> {
        let row = sqlx::query_as(
            "SELECT u.id, u.email, u.is_active, u.created_at, u.updated_at,
               ARRAY(
                   SELECT DISTINCT r.name COLLATE \"C\" FROM user_roles ur
                   JOIN roles r ON r.id = ur.role_id WHERE ur.user_id = u.id ORDER BY 1
               ),
               ARRAY(
                   SELECT DISTINCT p.name COLLATE \"C\" FROM user_roles ur
                   JOIN role_permissions rp ON rp.role_id = ur.role_id
                   JOIN permissions p ON p.id = rp.permission_id
                   WHERE ur.user_id = u.id ORDER BY 1
               )
             FROM users u WHERE u.id = $1 AND u.auth_version = $2 AND u.is_active",
        )
        .bind(user_id)
        .bind(auth_version)
        .fetch_optional(&self.0)
        .await
        .map_err(|_| AuthError::Unavailable)?;
        Ok(row.map(
            |(id, email, is_active, created_at, updated_at, roles, permissions)| Me {
                user: User {
                    id,
                    email,
                    is_active,
                    created_at,
                    updated_at,
                },
                roles,
                permissions,
            },
        ))
    }
}

/// Uses the users module to read and atomically replace the password.
impl PasswordStore for PgRegistration {
    async fn active_password_hash(
        &self,
        user_id: Uuid,
        auth_version: i64,
    ) -> Result<Option<String>, AuthError> {
        users::active_password_hash(&self.0, user_id, auth_version)
            .await
            .map_err(|_| AuthError::Unavailable)
    }

    async fn replace_password(
        &self,
        user_id: Uuid,
        auth_version: i64,
        password_hash: &str,
        deadline: std::time::Instant,
    ) -> Result<bool, AuthError> {
        let deadline = Instant::from_std(deadline);
        retry_write("change_password", deadline, || async {
            let unavailable = || AttemptError::Rejected(WriteError::Unavailable);
            let mut tx = timeout_at(deadline, self.0.begin())
                .await
                .map_err(|_| unavailable())?
                .map_err(|_| unavailable())?;
            let write = timeout_at(
                deadline,
                users::replace_password(&mut tx, user_id, auth_version, password_hash),
            )
            .await
            .map_err(|_| unavailable())?
            .map(|changed| changed.then_some(()));
            finish_write(tx, write, deadline).await
        })
        .await
        .map(|changed| changed.is_some())
        .map_err(|error| match error {
            WriteError::Unavailable => AuthError::Unavailable,
            WriteError::OutcomeUnknown => AuthError::OutcomeUnknown,
        })
    }
}

#[cfg(test)]
mod tests {
    //! Simulate a lost commit response to check retry safety.

    use std::future::ready;

    use super::*;

    #[tokio::test]
    async fn an_unconfirmed_commit_is_never_replayed() {
        let mut attempts = 0;
        let result: Result<(), WriteError> =
            retry_write("register", Instant::now() + Duration::from_secs(1), || {
                attempts += 1;
                let disconnect = sqlx::Error::Io(std::io::ErrorKind::ConnectionReset.into());
                ready(Err(commit_failure(&disconnect)))
            })
            .await;
        assert!(matches!(result, Err(WriteError::OutcomeUnknown)));
        assert_eq!(attempts, 1);
    }
}
