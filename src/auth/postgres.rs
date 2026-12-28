//! PostgreSQL persistence for account authentication use cases.

use sqlx::PgPool;
use tokio::time::{Instant, timeout_at};
use uuid::Uuid;

use crate::{
    database::{
        read::observe_read,
        write::{AttemptError, WriteError, finish_write, retry_write},
    },
    roles,
    users::{self, Credentials, User},
};

use super::{
    error::{AuthError, RegistrationError},
    model::Me,
    service::{IdentityStore, LoginStore, MeStore, PasswordStore, RegistrationStore},
};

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
    /// Read the authenticated account and its effective roles and permissions.
    async fn me(&self, user_id: Uuid, auth_version: i64) -> Result<Option<Me>, AuthError> {
        let row = observe_read(&self.0, "auth.me", async |connection| {
            sqlx::query_as(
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
            .fetch_optional(connection)
            .await
        })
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
