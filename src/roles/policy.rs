//! Pure decisions for the administrator initialization transaction.

use super::{BootstrapError, BootstrapOutcome, model::BootstrapState};

/// Determines whether an active target is eligible for an Admin assignment.
///
/// # Errors
///
/// Rejects a missing or inactive target, or a new promotion when another
/// active administrator already exists.
pub(super) fn bootstrap(state: BootstrapState) -> Result<BootstrapOutcome, BootstrapError> {
    match (
        state.target_active,
        state.target_admin,
        state.other_active_admin,
    ) {
        (None, _, _) => Err(BootstrapError::UserNotFound),
        (Some(false), _, _) => Err(BootstrapError::UserInactive),
        (Some(true), true, _) => Ok(BootstrapOutcome::AlreadyAdmin),
        (Some(true), false, true) => Err(BootstrapError::ActiveAdminExists),
        (Some(true), false, false) => Ok(BootstrapOutcome::Promoted),
    }
}

#[cfg(test)]
mod tests {
    //! Check initialization decisions independently of the database.

    use super::*;

    #[test]
    fn target_must_exist_and_be_active_even_if_assigned_admin() {
        for (target_active, error) in [
            (None, BootstrapError::UserNotFound),
            (Some(false), BootstrapError::UserInactive),
        ] {
            assert_eq!(
                bootstrap(BootstrapState {
                    target_active,
                    target_admin: true,
                    other_active_admin: false,
                }),
                Err(error)
            );
        }
    }

    #[test]
    fn existing_admin_is_idempotent_even_with_other_active_admins() {
        assert_eq!(
            bootstrap(BootstrapState {
                target_active: Some(true),
                target_admin: true,
                other_active_admin: true,
            }),
            Ok(BootstrapOutcome::AlreadyAdmin)
        );
    }

    #[test]
    fn a_new_assignment_requires_no_other_active_admin() {
        for (other_active_admin, expected) in [
            (false, Ok(BootstrapOutcome::Promoted)),
            (true, Err(BootstrapError::ActiveAdminExists)),
        ] {
            assert_eq!(
                bootstrap(BootstrapState {
                    target_active: Some(true),
                    target_admin: false,
                    other_active_admin,
                }),
                expected
            );
        }
    }
}
