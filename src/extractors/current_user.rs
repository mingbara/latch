//! Validates the session once per request and exposes only the authenticated account ID.

use axum::{extract::FromRequestParts, http::request::Parts};
use uuid::Uuid;

use crate::{
    auth::{PgRegistration, Sessions, VerifiedSession},
    error::HttpError,
};

/// Account identity established by the authentication boundary.
#[derive(Clone, Copy)]
pub(crate) struct CurrentUser {
    /// Verified account ID. Only this module can construct an identity.
    id: Uuid,
}

/// Provides the authenticated identifier to downstream handlers.
impl CurrentUser {
    /// The account ID bound to the verified session.
    pub(crate) fn id(self) -> Uuid {
        self.id
    }
}

/// Extracts the identity without consuming the body or exposing session metadata.
impl<S: Sync> FromRequestParts<S> for CurrentUser {
    /// Authentication and dependency failures use the common API response.
    type Rejection = HttpError;

    /// Read the verified identity from request extensions or validate the cookie.
    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, HttpError> {
        let session = verified_session(parts).await?;
        Ok(Self {
            id: session.user_id,
        })
    }
}

/// Verify and cache the request's session. Only auth handlers need the version.
async fn verified_session(parts: &mut Parts) -> Result<VerifiedSession, HttpError> {
    if let Some(session) = parts.extensions.get::<VerifiedSession>() {
        return Ok(*session);
    }
    let sessions = parts
        .extensions
        .get::<Sessions>()
        .ok_or(HttpError::Internal)?;
    let accounts = parts
        .extensions
        .get::<PgRegistration>()
        .ok_or(HttpError::Internal)?;
    let session = sessions.verify(&parts.headers, accounts).await?;
    parts.extensions.insert(session);
    Ok(session)
}

/// Extracts the same cached session for auth endpoints that require its version.
impl<S: Sync> FromRequestParts<S> for VerifiedSession {
    /// Authentication and dependency failures use the common API response.
    type Rejection = HttpError;

    /// Authenticate this request before passing account version to the handler.
    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, HttpError> {
        verified_session(parts).await
    }
}
