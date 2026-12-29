//! Permission codes defined by the database catalog.
//!
//! The catalog migration defines the persisted names. These constants provide
//! the same codes to application code and integration tests.

/// Read the public data of users.
pub const USERS_READ: &str = "users.read";
/// Change account status.
pub const USERS_UPDATE: &str = "users.update";
/// Assign roles to users.
pub const USERS_ASSIGN_ROLES: &str = "users.assign_roles";
/// Read roles.
pub const ROLES_READ: &str = "roles.read";
/// Create roles.
pub const ROLES_CREATE: &str = "roles.create";
/// Modify roles and replace their assigned permissions.
pub const ROLES_UPDATE: &str = "roles.update";
/// Delete roles.
pub const ROLES_DELETE: &str = "roles.delete";
/// Read the permission catalog.
pub const PERMISSIONS_READ: &str = "permissions.read";

/// All permission codes shipped by this version.
pub const CATALOG: [&str; 8] = [
    USERS_READ,
    USERS_UPDATE,
    USERS_ASSIGN_ROLES,
    ROLES_READ,
    ROLES_CREATE,
    ROLES_UPDATE,
    ROLES_DELETE,
    PERMISSIONS_READ,
];

pub(crate) mod dto;
mod error;
mod http;
mod model;
mod postgres;
mod query;

pub use error::PermissionQueryError;
pub(crate) use http::list;
pub use postgres::PgPermissions;
pub(crate) use query::EffectivePermissions;
