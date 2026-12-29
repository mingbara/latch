//! Account authentication and its HTTP boundary.
//!
//! The [HTTP layer](self::http) validates the request and passes the
//! command to the [registration service](service::register). The service hashes
//! the password before invoking the [persistence port](service::RegistrationStore).
//! The [PostgreSQL adapter](postgres::PgAuth) commits the account and its
//! default role assignment in one transaction.

pub(crate) mod dto;
mod error;
mod http;
mod model;
mod password;
mod policy;
mod postgres;
mod rate_limit;
mod service;
mod session;
pub(crate) use rate_limit::AuthLimits;
pub(crate) use session::{COOKIE_NAME, Sessions, VerifiedSession};

pub(crate) use http::{REGISTER_PATH, router};
pub(crate) use password::PasswordHasher;
pub(crate) use postgres::PgAuth;
