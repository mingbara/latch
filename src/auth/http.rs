//! Axum routing, request validation, and response mapping for authentication.
//!
//! [`router`] installs [`check_request_headers`] before [`register`]. The handler
//! converts [`RegistrationRequest`] into [`Registration`] and returns a
//! [`UserResponse`] only after [`service::register`] succeeds.

use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
};

use axum::{
    Extension, Json, Router,
    extract::{ConnectInfo, DefaultBodyLimit, Request, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};

use super::{
    AuthLimits, PgAuth, Sessions, VerifiedSession,
    dto::{MeResponse, PasswordRequest},
    dto::{RegistrationRequest, UserResponse},
    error::AuthError,
    error::{InvalidRegistration, RegistrationError},
    model::Registration,
    password::PasswordHasher,
    policy, service,
};
use crate::{
    error::HttpError,
    request::{
        RequestDeadline, TRANSACTION_RESPONSE_MARGIN, check_empty_body, check_origin,
        has_json_content_type, json_error, single_header,
    },
};

/// The route for creating a new user account.
pub(crate) const REGISTER_PATH: &str = "/auth/register";
/// The route for revoking a browser session without a request body.
const LOGOUT_PATH: &str = "/auth/logout";
/// The maximum accepted size of an authentication request body in bytes.
const MAX_AUTH_BODY_BYTES: usize = 16 * 1024;

/// Dependencies shared by authentication handlers.
#[derive(Clone)]
struct AuthState {
    /// Account operations injected by the application.
    store: PgAuth,
    /// Bounded hashing and verification workers.
    password_hasher: PasswordHasher,
    /// Session lifecycle operations.
    sessions: Sessions,
    /// Shared attempt counters.
    limits: AuthLimits,
}

/// Assemble auth routes with common browser protections.
pub(crate) fn router(
    store: PgAuth,
    password_hasher: PasswordHasher,
    origin: &str,
    sessions: Sessions,
    limits: AuthLimits,
) -> Router {
    Router::new()
        .route(REGISTER_PATH, post(register))
        .route("/auth/login", post(login))
        .route(LOGOUT_PATH, post(logout))
        .route("/auth/me", get(me))
        .route("/auth/password", put(change_password))
        .layer(DefaultBodyLimit::max(MAX_AUTH_BODY_BYTES))
        .route_layer(middleware::from_fn_with_state(
            (Arc::<str>::from(origin), limits.clone()),
            check_request_headers,
        ))
        .with_state(AuthState {
            store,
            password_hasher,
            sessions,
            limits,
        })
}

/// Checks the origin, CSRF header, and media type before a mutation reaches the handler.
///
/// # Errors
///
/// Rejects missing, repeated, or invalid security headers and unsupported media types.
async fn check_request_headers(
    State((origin, limits)): State<(Arc<str>, AuthLimits)>,
    request: Request,
    next: Next,
) -> Result<Response, HttpError> {
    if !matches!(
        *request.method(),
        axum::http::Method::GET | axum::http::Method::HEAD
    ) {
        let headers = request.headers();
        check_origin(headers, &origin)?;
        if request.uri().path() == LOGOUT_PATH {
            return Ok(next.run(check_empty_body(request).await?).await);
        }
        if !has_json_content_type(headers) {
            return Err(HttpError::UnsupportedMediaType);
        }
    }
    if matches!(request.uri().path(), REGISTER_PATH | "/auth/login") {
        limits.ip(client_ip(&request, &limits)?)?;
    }
    Ok(next.run(request).await)
}

/// Resolve the client IP from the direct connection or its trusted proxy header.
///
/// An allowlisted peer must overwrite X-Real-IP with one plain IP address.
fn client_ip(request: &Request, limits: &AuthLimits) -> Result<Option<IpAddr>, HttpError> {
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|peer| peer.0.ip());
    if peer.is_some_and(|address| limits.trusts_proxy(address)) {
        return single_header(
            request.headers(),
            header::HeaderName::from_static("x-real-ip"),
        )
        .and_then(|address| address.parse().ok())
        .map(Some)
        .ok_or(HttpError::InvalidClientIp);
    }
    Ok(peer)
}

/// Validates the registration command and returns the new account after commit.
///
/// # Errors
///
/// Returns the HTTP error for an invalid body, rejected credentials, hashing failure,
/// or an unsuccessful or unconfirmed database operation.
async fn register(
    State(state): State<AuthState>,
    Extension(deadline): Extension<RequestDeadline>,
    json: Result<Json<RegistrationRequest>, JsonRejection>,
) -> Result<impl IntoResponse, HttpError> {
    let Json(request) = json.map_err(json_error)?;
    let registration = Registration::try_from(request)?;
    let user = service::register(
        &state.store,
        &state.password_hasher,
        registration,
        deadline.0 - TRANSACTION_RESPONSE_MARGIN,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(UserResponse::from(user))))
}

/// Maps registration field validation errors to their HTTP equivalents.
impl From<InvalidRegistration> for HttpError {
    /// Selects the HTTP error for the invalid field.
    fn from(error: InvalidRegistration) -> Self {
        match error {
            InvalidRegistration::Email => Self::InvalidEmail,
            InvalidRegistration::Password => Self::InvalidPassword,
        }
    }
}

/// Maps registration execution errors to their HTTP equivalents.
impl From<RegistrationError> for HttpError {
    /// Selects an HTTP error without exposing credential or database details.
    fn from(error: RegistrationError) -> Self {
        match error {
            RegistrationError::EmailConflict => Self::EmailConflict,
            RegistrationError::Unavailable => Self::DatabaseUnavailable,
            RegistrationError::OutcomeUnknown => Self::OutcomeUnknown,
            RegistrationError::HashCapacity => Self::CapacityUnavailable,
            RegistrationError::HashFailed => Self::Internal,
        }
    }
}

/// Verify both credentials before rotating the browser session.
async fn login(
    State(state): State<AuthState>,
    headers: HeaderMap,
    json: Result<Json<RegistrationRequest>, JsonRejection>,
) -> Result<impl IntoResponse, HttpError> {
    let Json(RegistrationRequest::Object { email, password }) = json.map_err(json_error)?;
    let email = policy::normalize_email(&email);
    if !policy::valid_email(&email) {
        return Err(HttpError::InvalidEmail);
    }
    state.limits.email(email.clone())?;
    let (profile, version) =
        service::login(&state.store, &state.password_hasher, &email, password).await?;
    let cookie = state
        .sessions
        .issue(&headers, profile.user.id, version)
        .await?;
    Ok((
        [(header::SET_COOKIE, cookie)],
        Json(MeResponse::from(profile)),
    ))
}

/// Delete the selected credential even if the account has since changed.
async fn logout(
    State(state): State<AuthState>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, HttpError> {
    Ok((
        StatusCode::NO_CONTENT,
        [(header::SET_COOKIE, state.sessions.logout(&headers).await?)],
    ))
}

/// Return the current account and effective permissions.
async fn me(
    State(state): State<AuthState>,
    session: VerifiedSession,
) -> Result<Json<MeResponse>, HttpError> {
    Ok(Json(
        service::me(&state.store, session.user_id, session.auth_version)
            .await?
            .into(),
    ))
}

/// Replace the account password before clearing the local cookie.
async fn change_password(
    State(state): State<AuthState>,
    session: VerifiedSession,
    Extension(deadline): Extension<RequestDeadline>,
    json: Result<Json<PasswordRequest>, JsonRejection>,
) -> Result<impl IntoResponse, HttpError> {
    let Json(PasswordRequest::Object {
        current_password,
        new_password,
    }) = json.map_err(json_error)?;
    service::change_password(
        &state.store,
        &state.password_hasher,
        session.user_id,
        session.auth_version,
        current_password,
        new_password,
        deadline.0 - TRANSACTION_RESPONSE_MARGIN,
    )
    .await?;
    Ok((
        StatusCode::NO_CONTENT,
        [(
            header::SET_COOKIE,
            state.sessions.after_password_change(session).await?,
        )],
    ))
}

/// Preserve credential privacy when reporting authentication failures.
impl From<AuthError> for HttpError {
    /// Select a stable client error for this operation.
    fn from(error: AuthError) -> Self {
        match error {
            AuthError::Unauthenticated => Self::Unauthenticated,
            AuthError::WrongPassword => Self::WrongPassword,
            AuthError::InvalidPassword => Self::InvalidPassword,
            AuthError::VersionConflict => Self::VersionConflict,
            AuthError::Unavailable => Self::DatabaseUnavailable,
            AuthError::OutcomeUnknown => Self::OutcomeUnknown,
            AuthError::HashCapacity => Self::CapacityUnavailable,
            AuthError::HashFailed => Self::Internal,
        }
    }
}

#[cfg(test)]
mod tests {
    //! Verify the proxy trust boundary through the auth request pipeline.

    use std::{
        net::Ipv4Addr,
        time::{Duration, Instant},
    };

    use axum::{body::Body, http::Method};
    use sqlx::postgres::PgPoolOptions;
    use tower::ServiceExt;

    use super::*;

    /// Origin used by proxy fixtures.
    const ORIGIN: &str = "https://app.example.test";
    /// Direct socket peer allowlisted as a reverse proxy.
    const PROXY: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 1);

    /// Assemble routes where malformed credential fields never reach the database.
    fn fixture() -> Router {
        let pool = PgPoolOptions::new()
            .connect_lazy("postgres://localhost/latch_test")
            .expect("valid PostgreSQL URL");
        router(
            PgAuth(pool.clone()),
            PasswordHasher::new(1),
            ORIGIN,
            Sessions::new(pool, true),
            AuthLimits::new([PROXY.into()].into()),
        )
        .layer(Extension(RequestDeadline(
            Instant::now() + Duration::from_secs(10),
        )))
    }

    /// Send an invalid credential payload that still consumes the IP budget.
    async fn attempt(
        router: &Router,
        path: &str,
        peer: Ipv4Addr,
        real_ip_values: &[&str],
    ) -> Response {
        let mut builder = Request::builder()
            .method(Method::POST)
            .uri(path)
            .header(header::ORIGIN, ORIGIN)
            .header("x-csrf-protection", "1")
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-forwarded-for", "203.0.113.99")
            .extension(ConnectInfo(SocketAddr::from((peer, 3000))));
        for value in real_ip_values {
            builder = builder.header("x-real-ip", *value);
        }
        let request = builder.body(Body::from("{}")).expect("valid request");
        router
            .clone()
            .oneshot(request)
            .await
            .expect("infallible router")
    }

    #[tokio::test]
    async fn trusted_proxy_requires_one_valid_ip_and_each_client_has_its_own_budget() {
        let router = fixture();
        for values in [
            &[][..],
            &["not-an-ip"],
            &["203.0.113.1:9000"],
            &["203.0.113.1, 203.0.113.2"],
            &["203.0.113.1", "203.0.113.1"],
        ] {
            let response = attempt(&router, "/auth/login", PROXY, values).await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        }
        for _ in 0..30 {
            let response = attempt(&router, "/auth/login", PROXY, &["203.0.113.1"]).await;
            assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        }
        let limited = attempt(&router, REGISTER_PATH, PROXY, &["203.0.113.1"]).await;
        assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
        let delay = limited.headers()[header::RETRY_AFTER]
            .to_str()
            .expect("retry delay is text")
            .parse::<u64>()
            .expect("retry delay is a number");
        assert!((1..=60).contains(&delay));
        let other = attempt(&router, REGISTER_PATH, PROXY, &["2001:db8::1"]).await;
        assert_eq!(other.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[tokio::test]
    async fn ignores_spoofed_client_ips_from_a_peer_outside_the_allowlist() {
        let router = fixture();
        let peer = Ipv4Addr::new(192, 0, 2, 2);
        for index in 1..=30 {
            let address = format!("203.0.113.{index}");
            let response = attempt(&router, REGISTER_PATH, peer, &[&address]).await;
            assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        }
        let limited = attempt(&router, "/auth/login", peer, &["bad", "duplicate"]).await;
        assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
    }
}
