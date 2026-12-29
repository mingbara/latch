//! Stable, sanitized HTTP error responses.

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Serialize;
use utoipa::ToSchema;

/// The shared JSON envelope for a sanitized API failure.
#[derive(Serialize, ToSchema)]
pub(crate) struct ErrorResponse {
    /// Public code and message for this failure.
    error: ErrorDetail,
}

/// Client-safe metadata about a failed request.
#[derive(Serialize, ToSchema)]
struct ErrorDetail {
    /// Stable machine-readable error identifier.
    code: &'static str,
    /// Human-readable message without internal details.
    message: &'static str,
}

/// API failure response with a stable code and client-safe message.
#[derive(Clone, Copy)]
pub(crate) enum HttpError {
    /// Authentication required.
    Unauthenticated,
    /// Permission denied.
    PermissionDenied,
    /// Incorrect current password.
    WrongPassword,
    /// A management request would violate a state constraint.
    ManagementConflict,
    /// Account version changed.
    VersionConflict,
    /// Too many requests.
    RateLimited(u64),
    /// No route matched the request path.
    NotFound,
    /// The matched route does not support the request method.
    MethodNotAllowed,
    /// A database dependency failed or exceeded its deadline.
    DatabaseUnavailable,
    /// The request exhausted its overall time budget.
    RequestTimeout,
    /// The request body could not be read as well-formed JSON.
    InvalidJson,
    /// A trusted proxy did not supply exactly one valid client IP.
    InvalidClientIp,
    /// The JSON payload did not match the expected fields.
    InvalidFields,
    /// The email did not meet the address format rules.
    InvalidEmail,
    /// The password did not meet the character count rules.
    InvalidPassword,
    /// The request body exceeded the endpoint limit.
    PayloadTooLarge,
    /// The request media type was missing or unsupported.
    UnsupportedMediaType,
    /// The request origin or CSRF header was missing or invalid.
    CsrfRejected,
    /// An account with the same normalized email already exists.
    EmailConflict,
    /// A database commit was attempted but could not be confirmed.
    OutcomeUnknown,
    /// A bounded resource for authentication attempts is exhausted.
    CapacityUnavailable,
    /// An internal operation failed unexpectedly.
    Internal,
}

/// Supplies the shared client and tracing error code.
impl HttpError {
    /// Return the stable machine-readable code independent of the response message.
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::Unauthenticated => "unauthenticated",
            Self::PermissionDenied => "permission_denied",
            Self::WrongPassword => "wrong_password",
            Self::VersionConflict => "version_conflict",
            Self::ManagementConflict => "management_conflict",
            Self::RateLimited(_) => "rate_limited",
            Self::NotFound => "not_found",
            Self::MethodNotAllowed => "method_not_allowed",
            Self::DatabaseUnavailable => "database_unavailable",
            Self::RequestTimeout => "request_timeout",
            Self::InvalidJson => "invalid_json",
            Self::InvalidClientIp => "invalid_client_ip",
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

    /// Return the status and sanitized body shared by the runtime and contract.
    pub(crate) const fn response_parts(self) -> (StatusCode, ErrorResponse) {
        let (status, message) = match self {
            Self::Unauthenticated => (StatusCode::UNAUTHORIZED, "Authentication required"),
            Self::PermissionDenied => (StatusCode::FORBIDDEN, "Permission denied"),
            Self::WrongPassword => (StatusCode::FORBIDDEN, "Incorrect current password"),
            Self::VersionConflict => (StatusCode::CONFLICT, "Account version changed"),
            Self::ManagementConflict => (StatusCode::CONFLICT, "Management state conflict"),
            Self::RateLimited(_) => (StatusCode::TOO_MANY_REQUESTS, "Too many requests"),
            Self::NotFound => (StatusCode::NOT_FOUND, "Resource not found"),
            Self::MethodNotAllowed => (StatusCode::METHOD_NOT_ALLOWED, "Method not allowed"),
            Self::DatabaseUnavailable => (StatusCode::SERVICE_UNAVAILABLE, "Database unavailable"),
            Self::RequestTimeout => (StatusCode::SERVICE_UNAVAILABLE, "Request timed out"),
            Self::InvalidJson => (StatusCode::BAD_REQUEST, "Malformed JSON"),
            Self::InvalidClientIp => (StatusCode::BAD_REQUEST, "Invalid client IP"),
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
                "The write outcome could not be confirmed",
            ),
            Self::CapacityUnavailable => (StatusCode::SERVICE_UNAVAILABLE, "Service busy"),
            Self::Internal => (StatusCode::INTERNAL_SERVER_ERROR, "Internal server error"),
        };
        let error = ErrorDetail {
            code: self.code(),
            message,
        };
        (status, ErrorResponse { error })
    }
}

/// Maps API failures to HTTP responses without exposing their internal causes.
impl IntoResponse for HttpError {
    /// Return the status and JSON error and attach the error for request tracing.
    fn into_response(self) -> Response {
        let (status, body) = self.response_parts();
        let mut response = (status, Json(body)).into_response();
        if let Self::RateLimited(seconds) = self {
            response
                .headers_mut()
                .insert(axum::http::header::RETRY_AFTER, seconds.into());
        }
        response.extensions_mut().insert(self);
        response
    }
}

/// Turns a read failure into a sanitized service-unavailable response.
impl From<crate::query::QueryUnavailable> for HttpError {
    /// Report dependency unavailability without exposing the query.
    fn from(_: crate::query::QueryUnavailable) -> Self {
        Self::DatabaseUnavailable
    }
}

/// Turns a permission lookup failure into a sanitized service-unavailable response.
impl From<crate::permissions::PermissionQueryError> for HttpError {
    /// Fail closed when the permission store is unavailable.
    fn from(_: crate::permissions::PermissionQueryError) -> Self {
        Self::DatabaseUnavailable
    }
}

/// Map management failures into stable and sanitized responses.
impl From<crate::roles::ManagementError> for HttpError {
    /// Preserve the client's actionable error category.
    fn from(error: crate::roles::ManagementError) -> Self {
        use crate::roles::ManagementError;
        match error {
            ManagementError::Forbidden => Self::PermissionDenied,
            ManagementError::Conflict => Self::ManagementConflict,
            ManagementError::NotFound => Self::NotFound,
            ManagementError::Invalid => Self::InvalidFields,
            ManagementError::Unavailable => Self::DatabaseUnavailable,
            ManagementError::OutcomeUnknown => Self::OutcomeUnknown,
        }
    }
}
