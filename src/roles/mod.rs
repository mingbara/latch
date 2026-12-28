//! Built-in roles, role queries, and assignment writes.

use uuid::{Uuid, uuid};

/// The default role for registered users.
pub const USER_ROLE_ID: Uuid = uuid!("00000000-0000-4000-8000-000000000001");

/// The administrator role.
pub const ADMIN_ROLE_ID: Uuid = uuid!("00000000-0000-4000-8000-000000000002");

pub(crate) mod assignment;
pub(crate) mod assignment_postgres;
pub(crate) mod assignment_service;
mod dto;
mod error;
mod http;
pub(crate) mod management;
mod model;
mod policy;
mod postgres;
mod query;
mod read_postgres;
mod service;
mod write_postgres;

pub(crate) use assignment_postgres::PgUserRoles;
pub use error::BootstrapError;
pub(crate) use error::ManagementError;
pub(crate) use http::{create, delete, detail, list, replace_permissions, update};
pub(crate) use model::AdminFacts;
pub use model::BootstrapOutcome;
pub(crate) use postgres::{PgBootstrap, assign_default_role};
pub(crate) use read_postgres::PgRoles;
pub(crate) use service::bootstrap_admin;
pub(crate) use write_postgres::PgRoleManagement;
