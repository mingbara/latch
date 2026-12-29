//! OpenAPI 3.1 composition shared by the offline exporter and development routes.

mod operations;
mod requests;
mod responses;

use utoipa::{
    PartialSchema, ToSchema,
    openapi::{
        Content, OpenApi, OpenApiBuilder, Paths, Ref, RefOr, Required, ResponseBuilder, Schema,
        Server,
        extensions::ExtensionsBuilder,
        info::InfoBuilder,
        path::{HttpMethod, OperationBuilder, Parameter, ParameterBuilder, ParameterIn},
        request_body::{RequestBody, RequestBodyBuilder},
        schema::{KnownFormat, ObjectBuilder, SchemaFormat, Type},
        security::{ApiKey, ApiKeyValue, SecurityRequirement, SecurityScheme},
    },
};

use crate::{auth::COOKIE_NAME, roles::ManagementOperation};
use responses::errors;

/// The cookie session policy for a documented operation.
enum Access {
    /// No session is required or consumed.
    Public,
    /// A session is accepted but may be absent.
    OptionalSession,
    /// A valid session is required.
    Session,
    /// A valid session and this named grant are required.
    Permission(&'static str),
    /// A valid session, built-in Admin membership and the operation's grant are required.
    Management(ManagementOperation),
}

/// Build the deterministic API contract without accessing deployment state.
pub fn document() -> OpenApi {
    OpenApiBuilder::new()
        .info(
            InfoBuilder::new()
                .title("Latch API")
                .version(env!("CARGO_PKG_VERSION"))
                .description(Some(
                    "Session authentication and role-based access control. Every response carries \
                    a server-generated X-Request-Id for log correlation. Business responses, \
                    including errors, include Cache-Control: no-store. The JSON body limit is 16 KiB \
                    for authentication and 2 MiB for management.",
                )),
        )
        .servers(Some([Server::new("/")]))
        .components(Some(operations::schemas().security_scheme(
            COOKIE_NAME,
            SecurityScheme::ApiKey(ApiKey::Cookie(ApiKeyValue::with_description(
                COOKIE_NAME,
                "Host-only, HttpOnly session cookie served at Path=/ with SameSite=Lax. \
                 Secure is required in production. The browser stores and sends this cookie. \
                 The session expires after 24 hours of inactivity or 7 days after login.",
            ))),
        ).build()))
        .paths(paths())
        .build()
}

/// Collect the business operations and readiness probe under their root-relative paths.
fn paths() -> Paths {
    let mut paths = Paths::new();
    operations::auth(&mut paths);
    operations::users(&mut paths);
    operations::roles(&mut paths);
    operations::permissions(&mut paths);
    operations::health(&mut paths);
    paths
}

/// Describe one operation with its success response, access policy and applicable errors.
fn operation(
    id: &str,
    tag: &str,
    description: &str,
    access: Access,
    success: (u16, ResponseBuilder),
    failures: &[crate::error::HttpError],
) -> OperationBuilder {
    let mut description = description.to_owned();
    let (permission, admin_required) = match access {
        Access::Permission(permission) => (Some(permission), false),
        Access::Management(operation) => (Some(operation.permission()), true),
        _ => (None, false),
    };
    let mut builder = OperationBuilder::new().operation_id(Some(id)).tag(tag);
    if let Some(permission) = permission {
        description.push_str(&format!(" Requires the `{permission}` permission."));
        let mut extensions = ExtensionsBuilder::new().add("x-required-permission", permission);
        if admin_required {
            description.push_str(" Requires membership in the built-in Admin role.");
            extensions = extensions.add("x-requires-admin", true);
        }
        builder = builder.extensions(Some(extensions.build()));
    }
    let session = SecurityRequirement::new(COOKIE_NAME, [] as [&str; 0]);
    builder
        .description(Some(description))
        .securities(Some(match access {
            Access::Public => vec![],
            Access::OptionalSession => vec![SecurityRequirement::default(), session],
            _ => vec![session],
        }))
        .responses(errors(failures))
        .response(success.0.to_string(), success.1.build())
}

/// Add a business operation with the shared cache and request tracking headers.
fn route(paths: &mut Paths, path: &str, method: HttpMethod, builder: OperationBuilder) {
    let operation = responses::headers(builder.build(), true);
    paths.add_path_operation(path, vec![method], operation);
}

/// Add a business mutation and apply the common browser request headers.
fn mutation(paths: &mut Paths, path: &str, method: HttpMethod, builder: OperationBuilder) {
    let builder = builder.parameter(origin()).parameter(csrf());
    route(paths, path, method, builder);
}

/// Describe the browser-supplied origin for a mutation.
fn origin() -> Parameter {
    ParameterBuilder::new()
        .name("Origin")
        .parameter_in(ParameterIn::Header)
        .required(Required::True)
        .schema(Some(String::schema()))
        .description(Some(
            "Browser-supplied origin. Exactly one value must match the configured origin, \
             including scheme and port. Absent, null, repeated, or mismatched values return 403.",
        ))
        .build()
}

/// Describe the fixed anti-CSRF value for a mutation.
fn csrf() -> Parameter {
    ParameterBuilder::new()
        .name("X-CSRF-Protection")
        .parameter_in(ParameterIn::Header)
        .required(Required::True)
        .schema(Some(
            ObjectBuilder::new()
                .schema_type(Type::String)
                .enum_values(Some(["1"]))
                .default(Some(serde_json::json!("1"))),
        ))
        .example(Some(serde_json::json!("1")))
        .description(Some("Exactly one header value of `1` is required."))
        .build()
}

/// Reference a registered DTO by its OpenAPI component name.
fn schema<T: ToSchema>() -> Ref {
    Ref::from_schema_name(T::name())
}

/// Build a required JSON request body backed by a registered DTO.
fn json_request<T: ToSchema>(example: serde_json::Value) -> RequestBody {
    RequestBodyBuilder::new()
        .required(Some(Required::True))
        .content("application/json", json_content(schema::<T>(), example))
        .build()
}

/// Build a successful JSON response from its schema and sample payload.
fn json_response(
    description: &str,
    schema: impl Into<RefOr<Schema>>,
    example: serde_json::Value,
) -> ResponseBuilder {
    ResponseBuilder::new()
        .description(description)
        .content("application/json", json_content(schema, example))
}

/// Document a JSON payload with one fictional example.
fn json_content(schema: impl Into<RefOr<Schema>>, example: serde_json::Value) -> Content {
    utoipa::openapi::ContentBuilder::new()
        .schema(Some(schema))
        .example(Some(example))
        .build()
}

/// Construct the UUID format shared by route parameters and tracing headers.
fn uuid_schema() -> ObjectBuilder {
    ObjectBuilder::new()
        .schema_type(Type::String)
        .format(Some(SchemaFormat::KnownFormat(KnownFormat::Uuid)))
}
