//! Business failures from administrator initialization.

use thiserror::Error;

/// Explains why the administrator initialization request did not succeed.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum BootstrapError {
    /// The target does not exist.
    #[error("target user does not exist")]
    UserNotFound,
    /// The target account is disabled.
    #[error("target user is inactive")]
    UserInactive,
    /// A different active administrator already exists.
    #[error("another active administrator already exists")]
    ActiveAdminExists,
    /// The store could not complete the operation.
    #[error("administrator initialization is unavailable")]
    Unavailable,
    /// The database did not confirm the promotion commit.
    #[error("outcome_unknown: check the target's current role assignments")]
    OutcomeUnknown,
}

/// Supplies safe codes for command diagnostics.
impl BootstrapError {
    /// Returns a stable code without database details.
    pub(crate) const fn code(&self) -> &'static str {
        match self {
            Self::UserNotFound => "user_not_found",
            Self::UserInactive => "user_inactive",
            Self::ActiveAdminExists => "active_admin_exists",
            Self::Unavailable => "unavailable",
            Self::OutcomeUnknown => "outcome_unknown",
        }
    }
}
