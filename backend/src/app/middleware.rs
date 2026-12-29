//! Request tracing, time budgets, and response cache policy.

use std::time::{Duration, Instant};

use axum::{
    extract::{MatchedPath, Request, State},
    http::{HeaderValue, header::CACHE_CONTROL},
    middleware::Next,
    response::{IntoResponse, Response},
};
use tokio::time::timeout_at;
use tracing::Instrument;
use uuid::Uuid;

use crate::{error::HttpError, request::RequestDeadline};

/// Total time allotted to processing a routed HTTP request.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Response header carrying the server-generated request identifier.
const REQUEST_ID_HEADER: &str = "x-request-id";

/// How the route group handles response cache headers.
#[derive(Clone, Copy)]
pub(super) enum CachePolicy {
    /// Preserve the headers set by readiness and the unmatched-route fallback.
    Preserve,
    /// Prevent caching of business responses, including errors.
    NoStore,
}

/// Assign fresh request and trace identifiers and enforce the request deadline.
///
/// Logs matched route templates and sanitized error codes. Returns the request
/// identifier on every response and prevents caching personal responses.
pub(super) async fn trace_request(
    State(cache): State<CachePolicy>,
    mut request: Request,
    next: Next,
) -> Response {
    let request_id = Uuid::new_v4();
    let trace_id = Uuid::new_v4();
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map_or("<unmatched>", MatchedPath::as_str);
    let span = tracing::info_span!(
        "http_request",
        %request_id,
        %trace_id,
        method = %request.method(),
        route,
    );

    async move {
        let started = Instant::now();
        let deadline = started + REQUEST_TIMEOUT;
        request.extensions_mut().insert(RequestDeadline(deadline));
        let mut response = timeout_at(deadline.into(), next.run(request))
            .await
            .unwrap_or_else(|_| HttpError::RequestTimeout.into_response());
        if matches!(cache, CachePolicy::NoStore) {
            response
                .headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        }
        response.headers_mut().insert(
            REQUEST_ID_HEADER,
            HeaderValue::from_str(&request_id.to_string())
                .expect("UUIDs contain only header-safe ASCII"),
        );
        let status = response.status();
        tracing::info!(
            status = status.as_u16(),
            duration_ms = started.elapsed().as_millis() as u64,
            operation = "http_request",
            outcome = if status.is_client_error() || status.is_server_error() {
                "failure"
            } else {
                "success"
            },
            error_code = response
                .extensions()
                .get::<HttpError>()
                .map(|error| error.code()),
            "HTTP request completed"
        );
        response
    }
    .instrument(span)
    .await
}
