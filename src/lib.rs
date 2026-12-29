//! Latch serves account authentication, protected RBAC directories, and database readiness checks.
//!
//! # Starting the server
//!
//! The server reads [`config::Config::from_env`] and passes the validated settings
//! to [`app::serve`]. Development startup calls [`database::initialize`]. Production
//! startup calls [`database::verify`] after a separate `server --migrate` run.
//! Use [`app::router()`] to exercise the HTTP routes with an existing pool.
//! Use [`openapi_document()`] to obtain the HTTP contract without opening a connection.
//!
//! # Following a registration
//!
//! 1. The HTTP handler checks the request and converts its JSON fields into
//!    a validated registration command.
//! 2. The service hashes the password before requesting a database transaction.
//! 3. The PostgreSQL adapter inserts the account and assigns the default
//!    [`roles::USER_ROLE_ID`] in one transaction.
//! 4. The handler returns public account fields. Registration creates no session.
//!
//! Run `cargo doc --no-deps --document-private-items --open` to explore the
//! internal modules. Start with `auth::http`, then follow `auth::service` to
//! the `RegistrationStore` implementation in `auth::postgres`.

pub mod app;
mod auth;
pub mod config;
pub mod database;
mod error;
mod extractors;
mod pagination;
pub mod permissions;
mod query;
mod request;
pub mod roles;
mod users;

pub use app::openapi_document;
