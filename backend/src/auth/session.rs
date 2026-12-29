//! PostgreSQL-backed login sessions and browser cookie handling.
//!
//! Creation uses the tower-sessions store. Expiry renewal updates an existing,
//! unexpired row so that a concurrent logout cannot recreate the session.

use std::{future::Future, time::Instant};

use axum::http::{HeaderMap, HeaderValue, header};
use serde_json::json;
use sqlx::PgPool;
use time::{Duration, OffsetDateTime};
use tower_sessions_core::{
    SessionStore,
    session::{Id, Record},
    session_store::Error as StoreError,
};
use tower_sessions_sqlx_store::PostgresStore;
use uuid::Uuid;

use super::{error::AuthError, postgres::PgAuth, service};
use crate::{database::read::observe_query, error::HttpError};

/// Browser credential name, shared by the issuing and clearing cookies.
pub(crate) const COOKIE_NAME: &str = "latch_session";
/// Time allowed between authenticated requests.
const IDLE: Duration = Duration::hours(24);
/// Time allowed after login, independent of activity.
const ABSOLUTE: Duration = Duration::days(7);

/// The identity and version verified for one request.
#[derive(Clone, Copy)]
pub(crate) struct VerifiedSession {
    /// Actual account identifier associated with the session.
    pub(crate) user_id: Uuid,
    /// Account authentication version captured when the session was created.
    pub(crate) auth_version: i64,
    /// Opaque identifier used only by the session boundary.
    id: Id,
}

/// Holds the session store, its shared pool, and the browser transport policy.
#[derive(Clone)]
pub(crate) struct Sessions {
    /// Pool used by update-only renewal and bounded cleanup.
    pool: PgPool,
    /// Adapter for the session record encoding and basic persistence.
    store: PostgresStore,
    /// When set, browsers must send cookies over HTTPS.
    secure: bool,
}

/// Reads, issues, renews, and revokes login sessions.
impl Sessions {
    /// Use the standard store schema initialized at deployment or development startup.
    pub(crate) fn new(pool: PgPool, secure: bool) -> Self {
        Self {
            store: PostgresStore::new(pool.clone()),
            pool,
            secure,
        }
    }

    /// Issue a fresh identifier after revoking any unambiguous old cookie.
    ///
    /// Returns a cookie only after the store confirms creation.
    pub(super) async fn issue(
        &self,
        headers: &HeaderMap,
        user_id: Uuid,
        auth_version: i64,
    ) -> Result<HeaderValue, HttpError> {
        self.revoke(headers).await?;
        let now = OffsetDateTime::now_utc();
        let mut record = Record {
            id: Id::default(),
            data: [
                ("user_id".into(), json!(user_id)),
                ("auth_version".into(), json!(auth_version)),
                ("issued_at".into(), json!(now.unix_timestamp())),
            ]
            .into(),
            expiry_date: now + IDLE,
        };
        observe_store("session.create", self.store.create(&mut record)).await?;
        self.cookie(&record.id.to_string(), None)
    }

    /// Revoke the current credential if present and return a clearing cookie.
    ///
    /// Returns an error if revocation cannot be confirmed.
    pub(super) async fn logout(&self, headers: &HeaderMap) -> Result<HeaderValue, HttpError> {
        self.revoke(headers).await?;
        self.clear_cookie()
    }

    /// Clear the persisted session after changing the password.
    ///
    /// The committed account version invalidates the credential even if cleanup fails.
    pub(super) async fn after_password_change(
        &self,
        session: VerifiedSession,
    ) -> Result<HeaderValue, HttpError> {
        // Keep cleanup within the response margin reserved by the password handler.
        let started = Instant::now();
        if tokio::time::timeout(
            std::time::Duration::from_millis(75),
            observe_store("session.delete", self.store.delete(&session.id)),
        )
        .await
        .is_err()
        {
            tracing::warn!(
                operation = "session.delete",
                outcome = "error",
                error_code = "deadline_exceeded",
                duration_ms = started.elapsed().as_secs_f64() * 1000.0,
                "session store operation failed"
            );
        }
        self.clear_cookie()
    }

    /// Check the stored timing and account version, then renew the still-live row.
    ///
    /// Returns an authentication rejection for a missing, expired or revoked credential,
    /// and a dependency error if the check or renewal could not complete.
    pub(crate) async fn verify(
        &self,
        headers: &HeaderMap,
        accounts: &PgAuth,
    ) -> Result<VerifiedSession, HttpError> {
        let id = cookie_id(headers)?.ok_or(HttpError::Unauthenticated)?;
        let record = observe_store("session.load", self.store.load(&id)).await?;
        let Some((session, issued_at)) = record
            .as_ref()
            .filter(|record| record.id == id)
            .and_then(session_data)
        else {
            return self.reject(id).await;
        };
        if expiry(OffsetDateTime::now_utc(), issued_at).is_none() {
            return self.reject(id).await;
        }

        match service::check_identity(accounts, session.user_id, session.auth_version).await {
            Ok(()) => {}
            Err(AuthError::Unauthenticated) => return self.reject(id).await,
            Err(error) => return Err(error.into()),
        }

        let Some(expires_at) = expiry(OffsetDateTime::now_utc(), issued_at) else {
            return self.reject(id).await;
        };
        let updated = observe_query(&self.pool, "session.renew", async |connection| {
            sqlx::query(
                "UPDATE tower_sessions.session
                 SET expiry_date = GREATEST(expiry_date, $2)
                 WHERE id = $1 AND expiry_date > clock_timestamp()
                     AND $3 > clock_timestamp()",
            )
            .bind(id.to_string())
            .bind(expires_at)
            .bind(issued_at + ABSOLUTE)
            .execute(connection)
            .await
        })
        .await
        .map_err(|_| HttpError::DatabaseUnavailable)?;
        if updated.rows_affected() == 0 {
            return self.reject(id).await;
        }
        Ok(session)
    }

    /// Delete up to the specified number of expired records, skipping locked rows.
    ///
    /// Returns the number removed or the underlying SQL failure for sanitized logging.
    pub(crate) async fn cleanup_expired(&self, batch_size: i64) -> Result<u64, sqlx::Error> {
        sqlx::query(
            "DELETE FROM tower_sessions.session WHERE id IN (
                 SELECT id FROM tower_sessions.session
                 WHERE expiry_date <= statement_timestamp()
                 ORDER BY expiry_date LIMIT $1 FOR UPDATE SKIP LOCKED
             )",
        )
        .bind(batch_size)
        .execute(&self.pool)
        .await
        .map(|result| result.rows_affected())
    }

    /// Read the oldest expired record's age in seconds using the expiry index.
    ///
    /// Includes rows skipped due to locks. An empty result means no expired rows
    /// were visible at the start of this statement.
    pub(crate) async fn oldest_expired_age(&self) -> Result<Option<f64>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT EXTRACT(EPOCH FROM (statement_timestamp() - expiry_date))::double precision
             FROM tower_sessions.session
             WHERE expiry_date <= statement_timestamp()
             ORDER BY expiry_date LIMIT 1",
        )
        .fetch_optional(&self.pool)
        .await
    }

    /// Remove an invalid session before returning an authentication rejection.
    ///
    /// Expiry and account version prevent further use even if removal fails.
    async fn reject(&self, id: Id) -> Result<VerifiedSession, HttpError> {
        // The observer reports cleanup failures before returning.
        let _ = observe_store("session.delete", self.store.delete(&id)).await;
        Err(HttpError::Unauthenticated)
    }

    /// Delete the session selected by the incoming cookie, if any.
    async fn revoke(&self, headers: &HeaderMap) -> Result<(), HttpError> {
        if let Some(id) = cookie_id(headers)? {
            observe_store("session.delete", self.store.delete(&id)).await?;
        }
        Ok(())
    }

    /// Expire the same host-only root cookie used at login.
    pub(crate) fn clear_cookie(&self) -> Result<HeaderValue, HttpError> {
        self.cookie("", Some("0"))
    }

    /// Generate a host-only cookie. The credential must have a header-safe encoding.
    fn cookie(&self, credential: &str, max_age: Option<&str>) -> Result<HeaderValue, HttpError> {
        let mut value = format!("{COOKIE_NAME}={credential}; Path=/; HttpOnly; SameSite=Lax");
        if self.secure {
            value.push_str("; Secure");
        }
        if let Some(max_age) = max_age {
            value.push_str("; Max-Age=");
            value.push_str(max_age);
        }
        let mut header = HeaderValue::from_str(&value).map_err(|_| HttpError::Internal)?;
        header.set_sensitive(true);
        Ok(header)
    }
}

/// Read exactly one credential across all Cookie headers and ignore other names.
fn cookie_id(headers: &HeaderMap) -> Result<Option<Id>, HttpError> {
    let mut found = None;
    for value in headers.get_all(header::COOKIE) {
        for field in value
            .to_str()
            .map_err(|_| HttpError::Unauthenticated)?
            .split(';')
        {
            let Some((name, value)) = field.trim().split_once('=') else {
                continue;
            };
            if name == COOKIE_NAME {
                if found.is_some() {
                    return Err(HttpError::Unauthenticated);
                }
                found = Some(value);
            }
        }
    }
    Ok(found.and_then(|value| value.parse().ok()))
}

/// Read only complete, well-formed identity metadata.
fn session_data(record: &Record) -> Option<(VerifiedSession, OffsetDateTime)> {
    let user_id = record.data.get("user_id")?.as_str()?.parse().ok()?;
    let auth_version = record.data.get("auth_version")?.as_i64()?;
    let issued_at =
        OffsetDateTime::from_unix_timestamp(record.data.get("issued_at")?.as_i64()?).ok()?;
    Some((
        VerifiedSession {
            user_id,
            auth_version,
            id: record.id,
        },
        issued_at,
    ))
}

/// Cap the next inactivity deadline at the original login's absolute expiry.
fn expiry(now: OffsetDateTime, issued_at: OffsetDateTime) -> Option<OffsetDateTime> {
    let absolute = issued_at.checked_add(ABSOLUTE)?;
    (issued_at <= now && now < absolute).then(|| (now + IDLE).min(absolute))
}

/// Observe a store call using only timing and the error variant exposed by the store.
///
/// The store includes connection acquisition inside the future and flattens SQLx
/// errors to strings. Never emit or parse those strings.
async fn observe_store<T>(
    operation: &'static str,
    future: impl Future<Output = Result<T, StoreError>>,
) -> Result<T, HttpError> {
    let started = Instant::now();
    let result = future.await;
    let duration_ms = started.elapsed().as_secs_f64() * 1000.0;
    match result {
        Ok(value) => {
            tracing::info!(
                operation,
                duration_ms,
                outcome = "success",
                error_code = "none",
                "session store operation completed"
            );
            Ok(value)
        }
        Err(error) => {
            let error_code = match error {
                StoreError::Encode(_) => "encode",
                StoreError::Decode(_) => "decode",
                StoreError::Backend(_) => "store_backend",
            };
            tracing::warn!(
                operation,
                duration_ms,
                outcome = "error",
                error_code,
                "session store operation failed"
            );
            Err(HttpError::DatabaseUnavailable)
        }
    }
}

#[cfg(test)]
mod tests {
    //! Check duplicate credentials and absolute deadline calculation.

    use super::*;

    #[test]
    fn rejects_duplicate_session_cookies_across_header_lines() {
        let mut headers = HeaderMap::new();
        let id = Id::default();
        let credential = HeaderValue::from_str(&format!("{COOKIE_NAME}={id}")).unwrap();
        headers.append(header::COOKIE, credential.clone());
        assert_eq!(cookie_id(&headers).ok().flatten(), Some(id));
        headers.append(header::COOKIE, credential);
        assert!(cookie_id(&headers).is_err());
    }

    #[test]
    fn expiry_renews_until_the_seventh_day_boundary() {
        let issued = OffsetDateTime::UNIX_EPOCH;
        let before = issued + ABSOLUTE - Duration::hours(12);
        assert_eq!(expiry(issued, issued), Some(issued + IDLE));
        assert_eq!(expiry(before, issued), Some(issued + ABSOLUTE));
        assert_eq!(expiry(issued + ABSOLUTE, issued), None);
        assert_eq!(expiry(issued - Duration::seconds(1), issued), None);
    }
}
