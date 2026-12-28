//! Axum routing, request validation, and response mapping for registration.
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
    routing::post,
};

use super::{
    dto::{RegistrationRequest, UserResponse},
    error::{InvalidRegistration, RegistrationError},
    model::Registration,
    password::PasswordHasher,
    service::{self, RegistrationStore},
};
use crate::{app::RequestDeadline, error::HttpError};

/// The route for creating a new user account.
pub(crate) const REGISTER_PATH: &str = "/auth/register";
/// The maximum accepted size of a registration request body in bytes.
const MAX_REGISTRATION_BODY_BYTES: usize = 16 * 1024;
/// Time reserved for returning the transaction outcome before the HTTP deadline.
const TRANSACTION_RESPONSE_MARGIN: Duration = Duration::from_millis(100);

/// Registration dependencies shared by the route handler.
#[derive(Clone)]
struct RegistrationState<S> {
    /// The port that atomically creates the account and assigns its default role.
    store: S,
    /// The bounded password hasher shared between requests.
    password_hasher: PasswordHasher,
}

/// Builds the registration route with the configured origin and body limit.
///
/// The application must provide the request deadline extension.
pub(crate) fn router<S>(store: S, password_hasher: PasswordHasher, origin: &str) -> Router
where
    S: RegistrationStore + Clone + Send + Sync + 'static,
{
    Router::new()
        .route(REGISTER_PATH, post(register::<S>))
        .layer(DefaultBodyLimit::max(MAX_REGISTRATION_BODY_BYTES))
        .route_layer(middleware::from_fn_with_state(
            Arc::<str>::from(origin),
            check_request_headers,
        ))
        .with_state(RegistrationState {
            store,
            password_hasher,
        })
}

/// Checks the origin, CSRF header, and media type before a POST reaches the handler.
///
/// # Errors
///
/// Rejects missing, repeated, or invalid security headers and unsupported media types.
async fn check_request_headers(
    State(origin): State<Arc<str>>,
    request: Request,
    next: Next,
) -> Result<Response, HttpError> {
    if request.method() == axum::http::Method::POST {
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
        if !content_type.is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"))
        {
            return Err(HttpError::UnsupportedMediaType);
        }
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
async fn register<S>(
    State(state): State<RegistrationState<S>>,
    Extension(deadline): Extension<RequestDeadline>,
    json: Result<Json<RegistrationRequest>, JsonRejection>,
) -> Result<impl IntoResponse, HttpError>
where
    S: RegistrationStore + Clone + Send + Sync + 'static,
{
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
