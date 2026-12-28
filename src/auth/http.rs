use std::{sync::Arc, time::Duration};

use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Request, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::post,
};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use time::OffsetDateTime;
use uuid::Uuid;

use super::{
    password::PasswordHasher,
    postgres::PgRegistration,
    service::{self, InvalidRegistration, Registration, RegistrationError},
};
use crate::{app::RequestDeadline, error::HttpError, users::User};

pub(crate) const REGISTER_PATH: &str = "/auth/register";
const MAX_REGISTRATION_BODY_BYTES: usize = 16 * 1024;
const TRANSACTION_RESPONSE_MARGIN: Duration = Duration::from_millis(100);

#[derive(Clone)]
struct RegistrationState {
    store: PgRegistration,
    password_hasher: PasswordHasher,
}

pub(crate) fn router(pool: PgPool, origin: &str, hash_concurrency: usize) -> Router {
    Router::new()
        .route(REGISTER_PATH, post(register))
        .layer(DefaultBodyLimit::max(MAX_REGISTRATION_BODY_BYTES))
        .route_layer(middleware::from_fn_with_state(
            Arc::<str>::from(origin),
            check_request_headers,
        ))
        .with_state(RegistrationState {
            store: PgRegistration(pool),
            password_hasher: PasswordHasher::new(hash_concurrency),
        })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, untagged)]
enum RegistrationRequest {
    Object { email: String, password: String },
}

#[derive(Serialize)]
struct UserResponse {
    id: Uuid,
    email: String,
    is_active: bool,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    updated_at: OffsetDateTime,
}

impl From<User> for UserResponse {
    fn from(user: User) -> Self {
        Self {
            id: user.id,
            email: user.email,
            is_active: user.is_active,
            created_at: user.created_at.to_offset(time::UtcOffset::UTC),
            updated_at: user.updated_at.to_offset(time::UtcOffset::UTC),
        }
    }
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

async fn register(
    State(state): State<RegistrationState>,
    Extension(deadline): Extension<RequestDeadline>,
    json: Result<Json<RegistrationRequest>, JsonRejection>,
) -> Result<impl IntoResponse, HttpError> {
    let Json(RegistrationRequest::Object { email, password }) = json.map_err(json_error)?;
    let registration = Registration::new(&email, password).map_err(|error| match error {
        InvalidRegistration::Email => HttpError::InvalidEmail,
        InvalidRegistration::Password => HttpError::InvalidPassword,
    })?;
    let user = service::register(
        &state.store,
        async |password| state.password_hasher.hash(password).await,
        registration,
        deadline.0 - TRANSACTION_RESPONSE_MARGIN,
    )
    .await
    .map_err(|error| match error {
        RegistrationError::EmailConflict => HttpError::EmailConflict,
        RegistrationError::Unavailable => HttpError::DatabaseUnavailable,
        RegistrationError::OutcomeUnknown => HttpError::OutcomeUnknown,
        RegistrationError::HashCapacity => HttpError::CapacityUnavailable,
        RegistrationError::HashFailed => HttpError::Internal,
    })?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_json_requires_exactly_the_documented_object_fields() {
        let valid = r#"{"email":"test@example.test","password":" whitespace kept "}"#;
        assert!(serde_json::from_str::<RegistrationRequest>(valid).is_ok());
        for invalid in [
            r#"["test@example.test"," whitespace kept "]"#,
            r#"{"email":"test@example.test","email":"other@example.test","password":" whitespace kept "}"#,
            r#"{"email":"test@example.test","password":" whitespace kept ","role_ids":[]}"#,
        ] {
            assert!(serde_json::from_str::<RegistrationRequest>(invalid).is_err());
        }
    }
}
