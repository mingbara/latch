//! Stable, sanitized HTTP error responses.

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::json;

#[derive(Clone, Copy)]
pub(crate) enum HttpError {
    NotFound,
    MethodNotAllowed,
    DatabaseUnavailable,
    RequestTimeout,
    InvalidJson,
    InvalidFields,
    InvalidEmail,
    InvalidPassword,
    PayloadTooLarge,
    UnsupportedMediaType,
    CsrfRejected,
    EmailConflict,
    OutcomeUnknown,
    CapacityUnavailable,
    Internal,
}

impl HttpError {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::MethodNotAllowed => "method_not_allowed",
            Self::DatabaseUnavailable => "database_unavailable",
            Self::RequestTimeout => "request_timeout",
            Self::InvalidJson => "invalid_json",
            Self::InvalidFields => "invalid_fields",
            Self::InvalidEmail => "invalid_email",
            Self::InvalidPassword => "invalid_password",
            Self::PayloadTooLarge => "payload_too_large",
            Self::UnsupportedMediaType => "unsupported_media_type",
            Self::CsrfRejected => "csrf_rejected",
            Self::EmailConflict => "email_conflict",
            Self::OutcomeUnknown => "outcome_unknown",
            Self::CapacityUnavailable => "capacity_unavailable",
            Self::Internal => "internal_error",
        }
    }
}

impl IntoResponse for HttpError {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            Self::NotFound => (StatusCode::NOT_FOUND, "Resource not found"),
            Self::MethodNotAllowed => (StatusCode::METHOD_NOT_ALLOWED, "Method not allowed"),
            Self::DatabaseUnavailable => (StatusCode::SERVICE_UNAVAILABLE, "Database unavailable"),
            Self::RequestTimeout => (StatusCode::SERVICE_UNAVAILABLE, "Request timed out"),
            Self::InvalidJson => (StatusCode::BAD_REQUEST, "Malformed JSON"),
            Self::InvalidFields => (StatusCode::UNPROCESSABLE_ENTITY, "Invalid request fields"),
            Self::InvalidEmail => (StatusCode::UNPROCESSABLE_ENTITY, "Invalid email"),
            Self::InvalidPassword => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "Password must contain 15 to 128 characters",
            ),
            Self::PayloadTooLarge => (StatusCode::PAYLOAD_TOO_LARGE, "Request body too large"),
            Self::UnsupportedMediaType => (
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "Expected application/json",
            ),
            Self::CsrfRejected => (
                StatusCode::FORBIDDEN,
                "Request origin or CSRF header rejected",
            ),
            Self::EmailConflict => (StatusCode::CONFLICT, "Email already registered"),
            Self::OutcomeUnknown => (
                StatusCode::SERVICE_UNAVAILABLE,
                "The registration outcome could not be confirmed",
            ),
            Self::CapacityUnavailable => (StatusCode::SERVICE_UNAVAILABLE, "Service busy"),
            Self::Internal => (StatusCode::INTERNAL_SERVER_ERROR, "Internal server error"),
        };
        let body = Json(json!({"error": {"code": self.code(), "message": message}}));
        let mut response = (status, body).into_response();
        response.extensions_mut().insert(self);
        response
    }
}
