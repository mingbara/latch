//! Shared HTTP request deadlines and validation for browser mutations.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    body::{HttpBody, to_bytes},
    extract::{Request, State, rejection::JsonRejection},
    http::{HeaderMap, Method, StatusCode, header},
    middleware::Next,
    response::Response,
};

use crate::error::HttpError;

/// Shared deadline for a handler and any deadline-aware work it starts.
#[derive(Clone, Copy)]
pub(crate) struct RequestDeadline(
    /// Monotonic instant when the request budget expires.
    pub(crate) Instant,
);

/// Time reserved for responding after a deadline-aware transaction finishes.
pub(crate) const TRANSACTION_RESPONSE_MARGIN: Duration = Duration::from_millis(100);

/// Require the configured origin and the mandatory CSRF header.
pub(crate) fn check_origin(headers: &HeaderMap, origin: &str) -> Result<(), HttpError> {
    if single_header(headers, header::ORIGIN) != Some(origin)
        || single_header(
            headers,
            header::HeaderName::from_static("x-csrf-protection"),
        ) != Some("1")
    {
        return Err(HttpError::CsrfRejected);
    }
    Ok(())
}

/// Accept exactly one application/json media type, allowing parameters.
pub(crate) fn has_json_content_type(headers: &HeaderMap) -> bool {
    single_header(headers, header::CONTENT_TYPE)
        .and_then(|value| value.split(';').next())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"))
}

/// Check security headers and require JSON when a management operation carries a body.
pub(crate) async fn check_management_headers(
    State(origin): State<Arc<str>>,
    request: Request,
    next: Next,
) -> Result<Response, HttpError> {
    let headers = request.headers();
    check_origin(headers, &origin)?;
    let bodyless_delete = request.method() == Method::DELETE
        && request.body().is_end_stream()
        && !headers.contains_key(header::CONTENT_TYPE);
    if !bodyless_delete && !has_json_content_type(headers) {
        return Err(HttpError::UnsupportedMediaType);
    }
    if request.method() == Method::DELETE && !request.body().is_end_stream() {
        let (parts, body) = request.into_parts();
        let empty = to_bytes(body, 0).await.is_ok();
        if !empty {
            return Err(HttpError::InvalidFields);
        }
        return Ok(next
            .run(Request::from_parts(parts, axum::body::Body::empty()))
            .await);
    }
    Ok(next.run(request).await)
}

/// Read a header only when exactly one valid text value is present.
fn single_header(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    let values = headers.get_all(name);
    let mut values = values.iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

/// Map an Axum JSON rejection to a stable HTTP error.
pub(crate) fn json_error(error: JsonRejection) -> HttpError {
    match error.status() {
        StatusCode::UNSUPPORTED_MEDIA_TYPE => HttpError::UnsupportedMediaType,
        StatusCode::UNPROCESSABLE_ENTITY => HttpError::InvalidFields,
        StatusCode::PAYLOAD_TOO_LARGE => HttpError::PayloadTooLarge,
        _ => HttpError::InvalidJson,
    }
}
