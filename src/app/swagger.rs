//! Development-only OpenAPI JSON and same-origin Swagger UI delivery.

use axum::{
    Router,
    extract::Request,
    http::{HeaderValue, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use utoipa_swagger_ui::SwaggerUi;

use super::openapi_json;
use crate::error::HttpError;

/// URL of the development API document.
const DOCUMENT_PATH: &str = "/api-docs/openapi.json";
/// Path to the initializer loaded by the bundled HTML.
const INITIALIZER_PATH: &str = "/swagger-ui/swagger-initializer.js";
/// Constrain the UI and its requests to the origin serving the application.
const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";

/// Build the routes for the document and the self-hosted Swagger UI assets.
pub(super) fn router() -> Router {
    Router::from(SwaggerUi::new("/swagger-ui/"))
        .route(INITIALIZER_PATH, get(serve_initializer))
        .route_layer(middleware::from_fn(restrict_ui_resources))
        .route(DOCUMENT_PATH, get(serve_document))
}

/// Serve the same pretty-printed JSON emitted by the offline export example.
async fn serve_document() -> Result<impl IntoResponse, HttpError> {
    let json = openapi_json().map_err(|error| {
        tracing::error!(%error, "OpenAPI document serialization failed");
        HttpError::Internal
    })?;
    Ok(([(header::CONTENT_TYPE, "application/json")], json))
}

/// Serve the application initializer in place of the bundled one.
async fn serve_initializer() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("swagger-initializer.js"),
    )
}

/// Enforce the UI's resource policy on the bundled routes.
async fn restrict_ui_resources(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CONTENT_SECURITY_POLICY),
    );
    response
}
