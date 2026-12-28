//! PostgreSQL-backed login sessions and browser cookie handling.
//!
//! Creation uses the tower-sessions store. Expiry renewal updates an existing,
//! unexpired row so that a concurrent logout cannot recreate the session.

use axum::http::{HeaderMap, HeaderValue, header};
use serde_json::json;
use sqlx::PgPool;
use time::{Duration, OffsetDateTime};
use tower_sessions_core::{
    SessionStore,
    session::{Id, Record},
};
use tower_sessions_sqlx_store::PostgresStore;
use uuid::Uuid;

use super::{error::AuthError, postgres::PgRegistration, service};
use crate::error::HttpError;

/// Browser credential name, shared by the issuing and clearing cookies.
const COOKIE_NAME: &str = "latch_session";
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
        self.store
            .create(&mut record)
            .await
            .map_err(|_| dependency_failure("create"))?;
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
        if !matches!(
            tokio::time::timeout(
                std::time::Duration::from_millis(75),
                self.store.delete(&session.id)
            )
            .await,
            Ok(Ok(()))
        ) {
            tracing::warn!(
                operation = "password_change_session_cleanup",
                "could not remove revoked session"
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
        accounts: &PgRegistration,
    ) -> Result<VerifiedSession, HttpError> {
        let id = cookie_id(headers)?.ok_or(HttpError::Unauthenticated)?;
        let record = self
            .store
            .load(&id)
            .await
            .map_err(|_| dependency_failure("load"))?;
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
        let updated = sqlx::query(
            "UPDATE tower_sessions.session
             SET expiry_date = GREATEST(expiry_date, $2)
             WHERE id = $1 AND expiry_date > clock_timestamp()
                 AND $3 > clock_timestamp()",
        )
        .bind(id.to_string())
        .bind(expires_at)
        .bind(issued_at + ABSOLUTE)
        .execute(&self.pool)
        .await
        .map_err(|_| dependency_failure("renew"))?;
        if updated.rows_affected() == 0 {
            return self.reject(id).await;
        }
        Ok(session)
    }

    /// Delete up to 500 expired records, skipping rows locked by other requests.
    ///
    /// Returns the number removed or the underlying SQL failure for sanitized logging.
    pub(crate) async fn cleanup_expired(&self) -> Result<u64, sqlx::Error> {
        sqlx::query(
            "DELETE FROM tower_sessions.session WHERE id IN (
                 SELECT id FROM tower_sessions.session
                 WHERE expiry_date <= clock_timestamp()
                 ORDER BY expiry_date LIMIT 500 FOR UPDATE SKIP LOCKED
             )",
        )
        .execute(&self.pool)
        .await
        .map(|result| result.rows_affected())
    }

    /// Remove an invalid session before returning an authentication rejection.
    ///
    /// Expiry and account version prevent further use even if removal fails.
    async fn reject(&self, id: Id) -> Result<VerifiedSession, HttpError> {
        if self.store.delete(&id).await.is_err() {
            tracing::warn!(
                operation = "invalid_session_cleanup",
                "could not remove session"
            );
        }
        Err(HttpError::Unauthenticated)
    }

    /// Delete the session selected by the incoming cookie, if any.
    async fn revoke(&self, headers: &HeaderMap) -> Result<(), HttpError> {
        if let Some(id) = cookie_id(headers)? {
            self.store
                .delete(&id)
                .await
                .map_err(|_| dependency_failure("revoke"))?;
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

/// Log the failed store operation without logging the session or the driver error.
fn dependency_failure(operation: &'static str) -> HttpError {
    tracing::warn!(operation, "session store unavailable");
    HttpError::DatabaseUnavailable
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
