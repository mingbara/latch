//! Stable identifiers for the built-in roles.

use uuid::{Uuid, uuid};

/// The default role for registered users.
pub const USER_ROLE_ID: Uuid = uuid!("00000000-0000-4000-8000-000000000001");

/// The administrator role.
pub const ADMIN_ROLE_ID: Uuid = uuid!("00000000-0000-4000-8000-000000000002");

mod postgres;

pub(crate) use postgres::assign_default_role;
