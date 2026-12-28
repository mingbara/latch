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
}

impl HttpError {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::MethodNotAllowed => "method_not_allowed",
            Self::DatabaseUnavailable => "database_unavailable",
            Self::RequestTimeout => "request_timeout",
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
        };
        let body = Json(json!({"error": {"code": self.code(), "message": message}}));
        let mut response = (status, body).into_response();
        response.extensions_mut().insert(self);
        response
    }
}
