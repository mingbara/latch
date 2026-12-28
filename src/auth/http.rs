//! Axum routing, request validation, and response mapping for authentication.
//!
//! [`router`] installs [`check_request_headers`] before [`register`]. The handler
//! converts [`RegistrationRequest`] into [`Registration`] and returns a
//! [`UserResponse`] only after [`service::register`] succeeds.

use std::{sync::Arc, time::Duration};

use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Request, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};

use super::{
    AuthLimits, PgRegistration, Sessions, VerifiedSession,
    dto::{MeResponse, PasswordRequest},
    dto::{RegistrationRequest, UserResponse},
    error::AuthError,
    error::{InvalidRegistration, RegistrationError},
    model::Registration,
    password::PasswordHasher,
    policy, service,
};
use crate::{app::RequestDeadline, error::HttpError};

/// The route for creating a new user account.
pub(crate) const REGISTER_PATH: &str = "/auth/register";
/// The maximum accepted size of an authentication request body in bytes.
const MAX_AUTH_BODY_BYTES: usize = 16 * 1024;
/// Time reserved for returning the transaction outcome before the HTTP deadline.
const TRANSACTION_RESPONSE_MARGIN: Duration = Duration::from_millis(100);

/// Dependencies shared by authentication handlers.
#[derive(Clone)]
struct AuthState {
    /// Account operations injected by the application.
    store: PgRegistration,
    /// Bounded hashing and verification workers.
    password_hasher: PasswordHasher,
    /// Session lifecycle operations.
    sessions: Sessions,
    /// Shared attempt counters.
    limits: AuthLimits,
}

/// Assemble auth routes with common browser protections.
pub(crate) fn router(
    store: PgRegistration,
    password_hasher: PasswordHasher,
    origin: &str,
    sessions: Sessions,
    limits: AuthLimits,
) -> Router {
    Router::new()
        .route(REGISTER_PATH, post(register))
        .route("/auth/login", post(login))
        .route("/auth/logout", post(logout))
        .route("/auth/me", get(me))
        .route("/auth/password", put(change_password))
        .layer(DefaultBodyLimit::max(MAX_AUTH_BODY_BYTES))
        .route_layer(middleware::from_fn_with_state(
            (Arc::<str>::from(origin), limits.clone()),
            check_request_headers,
        ))
        .with_state(AuthState {
            store,
            password_hasher,
            sessions,
            limits,
        })
}

/// Checks the origin, CSRF header, and media type before a mutation reaches the handler.
///
/// # Errors
///
/// Rejects missing, repeated, or invalid security headers and unsupported media types.
async fn check_request_headers(
    State((origin, limits)): State<(Arc<str>, AuthLimits)>,
    request: Request,
    next: Next,
) -> Result<Response, HttpError> {
    if !matches!(
        *request.method(),
        axum::http::Method::GET | axum::http::Method::HEAD
    ) {
        let headers = request.headers();
        if single_header(headers, header::ORIGIN) != Some(origin.as_ref())
            || single_header(
                headers,
                header::HeaderName::from_static("x-csrf-protection"),
            ) != Some("1")
        {
            return Err(HttpError::CsrfRejected);
        }
        let content_type =
            single_header(headers, header::CONTENT_TYPE).and_then(|value| value.split(';').next());
        let empty_logout = request.uri().path() == "/auth/logout"
            && axum::body::HttpBody::is_end_stream(request.body())
            && !headers.contains_key(header::CONTENT_TYPE);
        if !empty_logout
            && !content_type
                .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"))
        {
            return Err(HttpError::UnsupportedMediaType);
        }
    }
    if matches!(request.uri().path(), REGISTER_PATH | "/auth/login") {
        let peer = request
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>();
        limits.ip(peer.map(|peer| peer.0.ip()))?;
    }
    Ok(next.run(request).await)
}

/// Reads a header only when it occurs once and its value can be read as text.
fn single_header(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    let values = headers.get_all(name);
    let mut values = values.iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

/// Validates the registration command and returns the new account after commit.
///
/// # Errors
///
/// Returns the HTTP error for an invalid body, rejected credentials, hashing failure,
/// or an unsuccessful or unconfirmed database operation.
async fn register(
    State(state): State<AuthState>,
    Extension(deadline): Extension<RequestDeadline>,
    json: Result<Json<RegistrationRequest>, JsonRejection>,
) -> Result<impl IntoResponse, HttpError> {
    let Json(request) = json.map_err(json_error)?;
    let registration = Registration::try_from(request)?;
    let user = service::register(
        &state.store,
        async |password| state.password_hasher.hash(password).await,
        registration,
        deadline.0 - TRANSACTION_RESPONSE_MARGIN,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(UserResponse::from(user))))
}

/// Maps an Axum JSON rejection to a stable HTTP error.
fn json_error(error: JsonRejection) -> HttpError {
    match error.status() {
        StatusCode::UNSUPPORTED_MEDIA_TYPE => HttpError::UnsupportedMediaType,
        StatusCode::UNPROCESSABLE_ENTITY => HttpError::InvalidFields,
        StatusCode::PAYLOAD_TOO_LARGE => HttpError::PayloadTooLarge,
        _ => HttpError::InvalidJson,
    }
}

/// Maps registration field validation errors to their HTTP equivalents.
impl From<InvalidRegistration> for HttpError {
    /// Selects the HTTP error for the invalid field.
    fn from(error: InvalidRegistration) -> Self {
        match error {
            InvalidRegistration::Email => Self::InvalidEmail,
            InvalidRegistration::Password => Self::InvalidPassword,
        }
    }
}

/// Maps registration execution errors to their HTTP equivalents.
impl From<RegistrationError> for HttpError {
    /// Selects an HTTP error without exposing credential or database details.
    fn from(error: RegistrationError) -> Self {
        match error {
            RegistrationError::EmailConflict => Self::EmailConflict,
            RegistrationError::Unavailable => Self::DatabaseUnavailable,
            RegistrationError::OutcomeUnknown => Self::OutcomeUnknown,
            RegistrationError::HashCapacity => Self::CapacityUnavailable,
            RegistrationError::HashFailed => Self::Internal,
        }
    }
}

/// Verify both credentials before rotating the browser session.
async fn login(
    State(state): State<AuthState>,
    headers: HeaderMap,
    json: Result<Json<RegistrationRequest>, JsonRejection>,
) -> Result<impl IntoResponse, HttpError> {
    let Json(RegistrationRequest::Object { email, password }) = json.map_err(json_error)?;
    let email = policy::normalize_email(&email);
    if !policy::valid_email(&email) {
        return Err(HttpError::InvalidEmail);
    }
    state.limits.email(email.clone())?;
    let (profile, version) =
        service::login(&state.store, &state.password_hasher, &email, password).await?;
    let cookie = state
        .sessions
        .issue(&headers, profile.user.id, version)
        .await?;
    Ok((
        [(header::SET_COOKIE, cookie)],
        Json(MeResponse::from(profile)),
    ))
}

/// Delete the selected credential even if the account has since changed.
async fn logout(
    State(state): State<AuthState>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, HttpError> {
    Ok((
        StatusCode::NO_CONTENT,
        [(header::SET_COOKIE, state.sessions.logout(&headers).await?)],
    ))
}

/// Return the current account and effective permissions.
async fn me(
    State(state): State<AuthState>,
    session: VerifiedSession,
) -> Result<Json<MeResponse>, HttpError> {
    Ok(Json(
        service::me(&state.store, session.user_id, session.auth_version)
            .await?
            .into(),
    ))
}

/// Replace the account password before clearing the local cookie.
async fn change_password(
    State(state): State<AuthState>,
    session: VerifiedSession,
    Extension(deadline): Extension<RequestDeadline>,
    json: Result<Json<PasswordRequest>, JsonRejection>,
) -> Result<impl IntoResponse, HttpError> {
    let Json(PasswordRequest::Object {
        current_password,
        new_password,
    }) = json.map_err(json_error)?;
    service::change_password(
        &state.store,
        &state.password_hasher,
        session.user_id,
        session.auth_version,
        current_password,
        new_password,
        deadline.0 - TRANSACTION_RESPONSE_MARGIN,
    )
    .await?;
    Ok((
        StatusCode::NO_CONTENT,
        [(
            header::SET_COOKIE,
            state.sessions.after_password_change(session).await?,
        )],
    ))
}

/// Preserve credential privacy when reporting authentication failures.
impl From<AuthError> for HttpError {
    /// Select a stable client error for this operation.
    fn from(error: AuthError) -> Self {
        match error {
            AuthError::Unauthenticated => Self::Unauthenticated,
            AuthError::WrongPassword => Self::WrongPassword,
            AuthError::InvalidPassword => Self::InvalidPassword,
            AuthError::VersionConflict => Self::VersionConflict,
            AuthError::Unavailable => Self::DatabaseUnavailable,
            AuthError::OutcomeUnknown => Self::OutcomeUnknown,
            AuthError::HashCapacity => Self::CapacityUnavailable,
            AuthError::HashFailed => Self::Internal,
        }
    }
}
