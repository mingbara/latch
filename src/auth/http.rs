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

pub(crate) const REGISTER_PATH: &str = "/auth/register";
const MAX_REGISTRATION_BODY_BYTES: usize = 16 * 1024;
const TRANSACTION_RESPONSE_MARGIN: Duration = Duration::from_millis(100);

#[derive(Clone)]
struct RegistrationState<S> {
    store: S,
    password_hasher: PasswordHasher,
}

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

fn single_header(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    let values = headers.get_all(name);
    let mut values = values.iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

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

fn json_error(error: JsonRejection) -> HttpError {
    match error.status() {
        StatusCode::UNSUPPORTED_MEDIA_TYPE => HttpError::UnsupportedMediaType,
        StatusCode::UNPROCESSABLE_ENTITY => HttpError::InvalidFields,
        StatusCode::PAYLOAD_TOO_LARGE => HttpError::PayloadTooLarge,
        _ => HttpError::InvalidJson,
    }
}

impl From<InvalidRegistration> for HttpError {
    fn from(error: InvalidRegistration) -> Self {
        match error {
            InvalidRegistration::Email => Self::InvalidEmail,
            InvalidRegistration::Password => Self::InvalidPassword,
        }
    }
}

impl From<RegistrationError> for HttpError {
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
