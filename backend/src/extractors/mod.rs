//! Axum extractors for authenticated identities and current permissions.

mod current_user;
mod require_permission;

pub(crate) use current_user::CurrentUser;
pub(crate) use require_permission::{RequirePermission, authorize};
