//! OpenAPI operations grouped by the HTTP boundary that supplies their DTOs.

use serde_json::{Value, json};
use utoipa::{
    IntoParams, PartialSchema, ToSchema,
    openapi::{
        Array, ComponentsBuilder, Paths, Required, ResponseBuilder,
        path::{HttpMethod::*, Parameter, ParameterBuilder, ParameterIn},
    },
};

use crate::{
    auth::{
        REGISTER_PATH,
        dto::{LoginRequest, MeResponse, PasswordRequest, RegistrationRequest},
    },
    error::{
        ErrorResponse,
        HttpError::{self, *},
    },
    pagination::{PageResponse, PaginationQuery},
    permissions::{PERMISSIONS_READ, ROLES_READ, USERS_READ, dto::PermissionResponse},
    roles::{
        ManagementOperation, USER_ROLE_ID,
        dto::{
            CreateRoleRequest, ReplacePermissionsRequest, RoleDetailResponse, RoleResponse,
            UpdateRoleRequest,
        },
    },
    users::dto::{RolesRequest, StatusRequest, UserDetailResponse, UserResponse},
};

use super::{
    super::health::ReadyResponse, Access, json_request, json_response, mutation, operation,
    responses, route, schema,
};

/// Fictional account identifier for request parameters and examples.
const USER_ID: &str = "0b9cbe38-506a-4444-94e9-6b1d8c20d197";
/// Fictional custom role identifier.
const ROLE_ID: &str = "fc43de7d-2231-4280-aa04-1907868ad312";
/// Fictional catalog identifier for the users.read grant.
const PERMISSION_ID: &str = "01f8aade-99ab-484c-bae9-718431074069";
/// Synthetic login email used in authentication examples.
const EMAIL: &str = "reader@example.test";

/// Errors common to account and role directory reads.
const DIRECTORY_ERRORS: &[HttpError] = &[
    Unauthenticated,
    PermissionDenied,
    InvalidFields,
    Internal,
    DatabaseUnavailable,
    RequestTimeout,
];

/// Errors common to JSON management writes.
const MANAGEMENT_JSON_ERRORS: &[HttpError] = &[
    InvalidJson,
    Unauthenticated,
    CsrfRejected,
    PermissionDenied,
    ManagementConflict,
    PayloadTooLarge,
    UnsupportedMediaType,
    InvalidFields,
    Internal,
    DatabaseUnavailable,
    OutcomeUnknown,
    RequestTimeout,
];

/// Register DTO schemas and their nested references.
pub(super) fn schemas() -> ComponentsBuilder {
    let mut nested = Vec::new();
    ErrorResponse::schemas(&mut nested);
    ReadyResponse::schemas(&mut nested);
    MeResponse::schemas(&mut nested);
    RoleDetailResponse::schemas(&mut nested);
    UserDetailResponse::schemas(&mut nested);
    ComponentsBuilder::new()
        .schemas_from_iter(nested)
        .schema_from::<ErrorResponse>()
        .schema_from::<ReadyResponse>()
        .schema(
            RegistrationRequest::name(),
            super::requests::strict_object::<RegistrationRequest>(None),
        )
        .schema(
            LoginRequest::name(),
            super::requests::strict_object::<LoginRequest>(None),
        )
        .schema(
            PasswordRequest::name(),
            super::requests::strict_object::<PasswordRequest>(None),
        )
        .schema_from::<MeResponse>()
        .schema_from::<UserResponse>()
        .schema_from::<UserDetailResponse>()
        .schema(
            StatusRequest::name(),
            super::requests::strict_object::<StatusRequest>(None),
        )
        .schema(
            RolesRequest::name(),
            super::requests::strict_object::<RolesRequest>(None),
        )
        .schema_from::<RoleResponse>()
        .schema_from::<RoleDetailResponse>()
        .schema(
            CreateRoleRequest::name(),
            super::requests::strict_object::<CreateRoleRequest>(None),
        )
        .schema(
            UpdateRoleRequest::name(),
            super::requests::strict_object::<UpdateRoleRequest>(Some(1)),
        )
        .schema(
            ReplacePermissionsRequest::name(),
            super::requests::strict_object::<ReplacePermissionsRequest>(None),
        )
        .schema_from::<PermissionResponse>()
}

/// Declare the registration, credential and session endpoints.
pub(super) fn auth(paths: &mut Paths) {
    let credentials = json!({"email": EMAIL, "password": "example passphrase only"});
    let register = operation(
        "register",
        "Authentication",
        "Create an enabled user with the default User role. Registration does not create a session. \
         The JSON body is limited to 16 KiB. Registration and login share a source IP rate limit.",
        Access::Public,
        (201, json_response("Account created.", schema::<UserResponse>(), user(true))),
        &[
            InvalidJson, InvalidClientIp, CsrfRejected, EmailConflict, PayloadTooLarge,
            UnsupportedMediaType, InvalidFields, InvalidEmail, InvalidPassword, RateLimited(1),
            Internal, DatabaseUnavailable, CapacityUnavailable, OutcomeUnknown, RequestTimeout,
        ],
    ).request_body(Some(json_request::<RegistrationRequest>(credentials.clone())));
    mutation(paths, REGISTER_PATH, Post, register);

    let login = operation(
        "login",
        "Authentication",
        "Authenticate and rotate the current browser session. Unknown, disabled and invalid \
         credentials return the same 401. The JSON body is limited to 16 KiB. Attempts are \
         limited per source IP and per normalized email.",
        Access::Public,
        (
            200,
            json_response("Signed-in profile.", schema::<MeResponse>(), profile()).header(
                "Set-Cookie",
                responses::cookie(
                    "Sets a fresh latch_session cookie at Path=/ with HttpOnly and SameSite=Lax. \
                 Secure is present when configured and required in production.",
                ),
            ),
        ),
        &[
            InvalidJson,
            InvalidClientIp,
            Unauthenticated,
            CsrfRejected,
            PayloadTooLarge,
            UnsupportedMediaType,
            InvalidFields,
            InvalidEmail,
            RateLimited(1),
            Internal,
            DatabaseUnavailable,
            CapacityUnavailable,
            RequestTimeout,
        ],
    )
    .request_body(Some(json_request::<LoginRequest>(credentials)));
    mutation(paths, "/auth/login", Post, login);

    let logout = operation(
        "logout",
        "Authentication",
        "Revoke the current browser session, if present. An empty request without a session is \
         accepted. Non-empty request content returns 422.",
        Access::OptionalSession,
        (
            204,
            ResponseBuilder::new().description("Signed out.").header(
                "Set-Cookie",
                responses::cookie("Clears the latch_session cookie at Path=/ with Max-Age=0."),
            ),
        ),
        &[
            Unauthenticated,
            CsrfRejected,
            UnsupportedMediaType,
            InvalidFields,
            Internal,
            DatabaseUnavailable,
            RequestTimeout,
        ],
    );
    mutation(paths, "/auth/logout", Post, logout);

    route(
        paths,
        "/auth/me",
        Get,
        operation(
            "getMe",
            "Authentication",
            "Return the current account with sorted, deduplicated role and permission names.",
            Access::Session,
            (
                200,
                json_response("Signed-in profile.", schema::<MeResponse>(), profile()),
            ),
            &[
                Unauthenticated,
                Internal,
                DatabaseUnavailable,
                RequestTimeout,
            ],
        ),
    );

    let change_password = operation(
        "changePassword",
        "Authentication",
        "Verify the current password, replace it, and invalidate existing sessions. \
         The JSON body is limited to 16 KiB.",
        Access::Session,
        (
            204,
            ResponseBuilder::new()
                .description("Password changed.")
                .header(
                    "Set-Cookie",
                    responses::cookie("Clears the latch_session cookie at Path=/ with Max-Age=0."),
                ),
        ),
        &[
            InvalidJson,
            Unauthenticated,
            CsrfRejected,
            WrongPassword,
            VersionConflict,
            PayloadTooLarge,
            UnsupportedMediaType,
            InvalidFields,
            InvalidPassword,
            Internal,
            DatabaseUnavailable,
            CapacityUnavailable,
            OutcomeUnknown,
            RequestTimeout,
        ],
    )
    .request_body(Some(json_request::<PasswordRequest>(json!({
        "current_password": "example passphrase only",
        "new_password": "updated example passphrase",
    }))));
    mutation(paths, "/auth/password", Put, change_password);
}

/// Declare authorized account directory and management operations.
pub(super) fn users(paths: &mut Paths) {
    route(
        paths,
        "/users",
        Get,
        operation(
            "listUsers",
            "Users",
            "List accounts in ascending creation order with UUID as the tie breaker.",
            Access::Permission(USERS_READ),
            (
                200,
                json_response(
                    "Page of accounts.",
                    PageResponse::<UserResponse>::schema(),
                    page(user(true)),
                ),
            ),
            DIRECTORY_ERRORS,
        )
        .parameters(Some(PaginationQuery::into_params(|| None))),
    );

    let errors = [DIRECTORY_ERRORS, &[NotFound]].concat();
    route(
        paths,
        "/users/{id}",
        Get,
        operation(
            "getUser",
            "Users",
            "Return the public account fields and the assigned role UUIDs in ascending order.",
            Access::Permission(USERS_READ),
            (
                200,
                json_response(
                    "Account and its assignments.",
                    schema::<UserDetailResponse>(),
                    extend(user(true), json!({"role_ids": [USER_ROLE_ID]})),
                ),
            ),
            &errors,
        )
        .parameter(id("Account UUID.", USER_ID)),
    );

    let errors = [MANAGEMENT_JSON_ERRORS, &[NotFound]].concat();
    mutation(
        paths,
        "/users/{id}",
        Patch,
        operation(
            "updateUserStatus",
            "Users",
            "Set an account's active status. Deactivation revokes its existing sessions. \
         Administrators cannot deactivate their own account or the last active administrator.",
            Access::Management(ManagementOperation::SetUserStatus),
            (
                200,
                json_response(
                    "Updated public account.",
                    schema::<UserResponse>(),
                    user(false),
                ),
            ),
            &errors,
        )
        .parameter(id("Account UUID.", USER_ID))
        .request_body(Some(json_request::<StatusRequest>(
            json!({"is_active": false}),
        ))),
    );

    mutation(paths, "/users/{id}/roles", Put, operation(
        "replaceUserRoles",
        "Users",
        "Replace the complete set of assigned roles. An empty array leaves only the default User \
         role, which is always retained. Repeated UUIDs are deduplicated. Administrators cannot \
         replace their own roles or remove the last active administrator.",
        Access::Management(ManagementOperation::ReplaceUserRoles),
        (204, ResponseBuilder::new().description("Roles replaced.")),
        &errors,
    ).parameter(id("Account UUID.", USER_ID))
        .request_body(Some(json_request::<RolesRequest>(json!({"role_ids": []})))));
}

/// Declare authorized role directory and management operations.
pub(super) fn roles(paths: &mut Paths) {
    route(
        paths,
        "/roles",
        Get,
        operation(
            "listRoles",
            "Roles",
            "List roles in ascending creation order with UUID as the tie breaker.",
            Access::Permission(ROLES_READ),
            (
                200,
                json_response(
                    "Page of roles.",
                    PageResponse::<RoleResponse>::schema(),
                    page(role()),
                ),
            ),
            DIRECTORY_ERRORS,
        )
        .parameters(Some(PaginationQuery::into_params(|| None))),
    );

    let errors = [DIRECTORY_ERRORS, &[NotFound]].concat();
    route(
        paths,
        "/roles/{id}",
        Get,
        operation(
            "getRole",
            "Roles",
            "Return a role's metadata and the assigned permission UUIDs in ascending order.",
            Access::Permission(ROLES_READ),
            (
                200,
                json_response(
                    "Role and its assignments.",
                    schema::<RoleDetailResponse>(),
                    extend(role(), json!({"permission_ids": [PERMISSION_ID]})),
                ),
            ),
            &errors,
        )
        .parameter(id("Role UUID.", ROLE_ID)),
    );

    mutation(
        paths,
        "/roles",
        Post,
        operation(
            "createRole",
            "Roles",
            "Create a custom role. The name is trimmed and must be unique. A description can be \
         omitted or null.",
            Access::Management(ManagementOperation::CreateRole),
            (
                201,
                json_response("Role created.", schema::<RoleResponse>(), role()),
            ),
            MANAGEMENT_JSON_ERRORS,
        )
        .request_body(Some(json_request::<CreateRoleRequest>(
            json!({"name": "Reader"}),
        ))),
    );

    let errors = [MANAGEMENT_JSON_ERRORS, &[NotFound]].concat();
    mutation(
        paths,
        "/roles/{id}",
        Patch,
        operation(
            "updateRole",
            "Roles",
            "Update a custom role's supplied fields. Supply at least one field. Send null for \
         description to clear it. Built-in roles cannot be modified.",
            Access::Management(ManagementOperation::UpdateRole),
            (
                200,
                json_response("Updated role.", schema::<RoleResponse>(), role()),
            ),
            &errors,
        )
        .parameter(id("Role UUID.", ROLE_ID))
        .request_body(Some(json_request::<UpdateRoleRequest>(
            json!({"description": null}),
        ))),
    );

    mutation(
        paths,
        "/roles/{id}",
        Delete,
        operation(
            "deleteRole",
            "Roles",
            "Delete an unused custom role. Built-in roles cannot be deleted. \
         Non-empty request content returns 422.",
            Access::Management(ManagementOperation::DeleteRole),
            (204, ResponseBuilder::new().description("Role deleted.")),
            &[
                Unauthenticated,
                CsrfRejected,
                PermissionDenied,
                NotFound,
                ManagementConflict,
                UnsupportedMediaType,
                InvalidFields,
                Internal,
                DatabaseUnavailable,
                OutcomeUnknown,
                RequestTimeout,
            ],
        )
        .parameter(id("Role UUID.", ROLE_ID)),
    );

    mutation(paths, "/roles/{id}/permissions", Put, operation(
        "replaceRolePermissions",
        "Roles",
        "Replace a custom role's complete set of permissions. An empty array clears all grants and \
         repeated UUIDs are deduplicated. Only users.read, roles.read and permissions.read can be \
         delegated. Built-in roles cannot be modified.",
        Access::Management(ManagementOperation::ReplaceRolePermissions),
        (204, ResponseBuilder::new().description("Permissions replaced.")),
        &errors,
    ).parameter(id("Role UUID.", ROLE_ID))
        .request_body(Some(json_request::<ReplacePermissionsRequest>(
            json!({"permission_ids": [PERMISSION_ID]}),
        ))));
}

/// Declare the authorized permission catalog.
pub(super) fn permissions(paths: &mut Paths) {
    route(
        paths,
        "/permissions",
        Get,
        operation(
            "listPermissions",
            "Permissions",
            "Return the public permission catalog.",
            Access::Permission(PERMISSIONS_READ),
            (
                200,
                json_response(
                    "Permission catalog.",
                    Array::new(schema::<PermissionResponse>()),
                    json!([{"id": PERMISSION_ID, "name": USERS_READ, "description": "Read users"}]),
                ),
            ),
            &[
                Unauthenticated,
                PermissionDenied,
                Internal,
                DatabaseUnavailable,
                RequestTimeout,
            ],
        ),
    );
}

/// Declare the public PostgreSQL readiness probe outside the business cache policy.
pub(super) fn health(paths: &mut Paths) {
    let ready = operation(
        "checkReadiness",
        "Health",
        "Probe PostgreSQL connectivity. Startup checks schema compatibility separately.",
        Access::Public,
        (
            200,
            json_response(
                "PostgreSQL is ready.",
                schema::<ReadyResponse>(),
                json!({"status": "ready"}),
            ),
        ),
        &[DatabaseUnavailable, RequestTimeout],
    );
    paths.add_path_operation(
        "/ready",
        vec![Get],
        responses::headers(ready.build(), false),
    );
}

/// Describe a required UUID path parameter with a fictional example.
fn id(description: &str, example: &str) -> Parameter {
    ParameterBuilder::new()
        .name("id")
        .parameter_in(ParameterIn::Path)
        .required(Required::True)
        .schema(Some(super::uuid_schema()))
        .description(Some(description))
        .example(Some(json!(example)))
        .build()
}

/// Provide a public account example with the requested activity state.
fn user(is_active: bool) -> Value {
    json!({
        "id": USER_ID, "email": EMAIL, "is_active": is_active,
        "created_at": "2026-01-02T03:04:05Z", "updated_at": "2026-01-02T03:04:05Z",
    })
}

/// Provide the corresponding signed-in account and its default assignments.
fn profile() -> Value {
    extend(user(true), json!({"roles": ["User"], "permissions": []}))
}

/// Provide a fictional custom role.
fn role() -> Value {
    json!({"id": ROLE_ID, "name": "Reader", "description": null, "is_builtin": false})
}

/// Wrap a single example item in a directory page.
fn page(item: Value) -> Value {
    json!({"items": [item], "page": 1, "per_page": 20, "total": 1})
}

/// Merge example object fields to match the flattened response DTOs.
fn extend(mut example: Value, additional: Value) -> Value {
    if let (Some(example), Value::Object(additional)) = (example.as_object_mut(), additional) {
        example.extend(additional);
    }
    example
}
