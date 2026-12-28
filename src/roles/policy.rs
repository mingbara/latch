//! Pure administrator initialization, role validation, and delegation rules.

use uuid::Uuid;

use crate::permissions::{PERMISSIONS_READ, ROLES_READ, USERS_READ};

use super::{
    ADMIN_ROLE_ID, BootstrapError, BootstrapOutcome, ManagementError, USER_ROLE_ID,
    model::BootstrapState,
};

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

/// Normalize and validate a custom role's display name.
pub(super) fn role_name(name: &str) -> Result<String, ManagementError> {
    let trimmed = name.trim();
    if !(1..=64).contains(&trimmed.chars().count()) || trimmed.contains('\0') {
        return Err(ManagementError::Invalid);
    }
    Ok(trimmed.to_owned())
}

/// Validate description length while preserving whitespace.
pub(super) fn role_description(description: &str) -> Result<(), ManagementError> {
    if description.chars().count() > 500 || description.contains('\0') {
        return Err(ManagementError::Invalid);
    }
    Ok(())
}

/// Reject modifications to the identities or grants of built-in roles.
pub(super) fn ensure_custom_role(id: Uuid) -> Result<(), ManagementError> {
    if matches!(id, ADMIN_ROLE_ID | USER_ROLE_ID) {
        return Err(ManagementError::Forbidden);
    }
    Ok(())
}

/// Allow custom roles to receive only catalog entries marked as delegable.
pub(super) fn ensure_delegable(names: &[String]) -> Result<(), ManagementError> {
    if names
        .iter()
        .any(|name| !matches!(name.as_str(), USERS_READ | ROLES_READ | PERMISSIONS_READ))
    {
        return Err(ManagementError::Forbidden);
    }
    Ok(())
}

#[cfg(test)]
mod management_tests {
    //! Verify management input and privilege rules without storage.

    use super::*;

    #[test]
    fn role_fields_enforce_unicode_lengths_and_reject_nul() {
        assert_eq!(role_name("  閱讀者  "), Ok("閱讀者".to_owned()));
        assert_eq!(role_name("   "), Err(ManagementError::Invalid));
        assert_eq!(role_name(&"字".repeat(65)), Err(ManagementError::Invalid));
        assert_eq!(role_description(&"字".repeat(500)), Ok(()));
        assert_eq!(
            role_description(&"字".repeat(501)),
            Err(ManagementError::Invalid)
        );
        assert_eq!(role_description("\0"), Err(ManagementError::Invalid));
    }

    #[test]
    fn built_ins_and_management_grants_are_protected() {
        assert_eq!(
            ensure_custom_role(ADMIN_ROLE_ID),
            Err(ManagementError::Forbidden)
        );
        assert_eq!(
            ensure_custom_role(USER_ROLE_ID),
            Err(ManagementError::Forbidden)
        );
        assert_eq!(ensure_custom_role(Uuid::new_v4()), Ok(()));
        assert_eq!(ensure_delegable(&[USERS_READ.to_owned()]), Ok(()));
        assert_eq!(
            ensure_delegable(&["roles.delete".to_owned()]),
            Err(ManagementError::Forbidden)
        );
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
