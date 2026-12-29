//! Shared OpenAPI response headers and examples derived from the runtime error mapping.

use std::collections::BTreeMap;

use axum::http::StatusCode;
use serde_json::json;
use utoipa::{
    PartialSchema,
    openapi::{
        ContentBuilder, RefOr, ResponseBuilder, Responses,
        example::ExampleBuilder,
        header::{Header, HeaderBuilder},
        path::Operation,
        schema::{ObjectBuilder, Type},
    },
};

use crate::error::{ErrorResponse, HttpError};

use super::schema;

/// Describe each applicable status with examples of the stable codes it can return.
pub(super) fn errors(failures: &[HttpError]) -> Responses {
    let mut by_status = BTreeMap::<_, Vec<_>>::new();
    for &failure in failures {
        by_status
            .entry(failure.response_parts().0)
            .or_default()
            .push(failure);
    }
    let mut responses = Responses::new();
    for (status, failures) in by_status {
        let examples = failures.into_iter().map(|failure| {
            let (_, body) = failure.response_parts();
            let example = ExampleBuilder::new().value(Some(json!(body))).build();
            (failure.code(), example)
        });
        let mut response = ResponseBuilder::new()
            .description(status.canonical_reason().unwrap_or("Request failed"))
            .content(
                "application/json",
                ContentBuilder::new()
                    .schema(Some(schema::<ErrorResponse>()))
                    .examples_from_iter(examples)
                    .build(),
            );
        if status == StatusCode::TOO_MANY_REQUESTS {
            response = response.header(
                "Retry-After",
                HeaderBuilder::new()
                    .schema(
                        ObjectBuilder::new()
                            .schema_type(Type::Integer)
                            .minimum(Some(1)),
                    )
                    .description(Some("Seconds to wait before retrying."))
                    .build(),
            );
        }
        responses
            .responses
            .insert(status.as_str().to_owned(), response.build().into());
    }
    responses
}

/// Add headers set by the shared tracing and business cache middleware.
pub(super) fn headers(mut operation: Operation, no_store: bool) -> Operation {
    for response in operation.responses.responses.values_mut() {
        if let RefOr::T(response) = response {
            response.headers.insert(
                "X-Request-Id".to_owned(),
                HeaderBuilder::new()
                    .schema(super::uuid_schema())
                    .description(Some(
                        "Server-generated UUID for correlation with request logs.",
                    ))
                    .build(),
            );
            if no_store {
                response.headers.insert(
                    "Cache-Control".to_owned(),
                    HeaderBuilder::new()
                        .schema(
                            ObjectBuilder::new()
                                .schema_type(Type::String)
                                .enum_values(Some(["no-store"])),
                        )
                        .description(Some("Business responses must not be cached."))
                        .build(),
                );
            }
        }
    }
    operation
}

/// Document a successful session issue or clearing cookie without exposing a credential.
pub(super) fn cookie(description: &str) -> Header {
    HeaderBuilder::new()
        .schema(String::schema())
        .description(Some(description))
        .build()
}
