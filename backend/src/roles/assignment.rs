//! Pure policy for role assignments and administrator protection.

use std::collections::BTreeSet;

use uuid::Uuid;

use super::{ADMIN_ROLE_ID, AdminFacts, ManagementError, USER_ROLE_ID};

/// Deduplicate requested IDs and unconditionally retain the built-in User role.
pub(super) fn normalize(role_ids: Vec<Uuid>) -> BTreeSet<Uuid> {
    role_ids.into_iter().chain([USER_ROLE_ID]).collect()
}

/// Prevent changes that would remove the last active administrator.
pub(crate) fn protect_active_admin(
    facts: &AdminFacts,
    target_active: bool,
) -> Result<(), ManagementError> {
    if target_active && facts.target_admin && !facts.other_active_admin {
        return Err(ManagementError::Conflict);
    }
    Ok(())
}

/// Reject self-assignment changes and removal of the final active administrator.
pub(super) fn assignment_changes(
    actor: Uuid,
    target: Uuid,
    previous: &BTreeSet<Uuid>,
    desired: &BTreeSet<Uuid>,
    target_active: bool,
    facts: &AdminFacts,
) -> Result<bool, ManagementError> {
    if previous == desired {
        return Ok(false);
    }
    if actor == target {
        return Err(ManagementError::Conflict);
    }
    if !desired.contains(&ADMIN_ROLE_ID) {
        protect_active_admin(facts, target_active)?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    //! Exercise assignment rules without executing SQL.

    use super::*;

    #[test]
    fn normalization_deduplicates_ids_and_inserts_default() {
        assert_eq!(normalize(vec![]), BTreeSet::from([USER_ROLE_ID]));
        assert_eq!(
            normalize(vec![ADMIN_ROLE_ID, USER_ROLE_ID, ADMIN_ROLE_ID]),
            BTreeSet::from([USER_ROLE_ID, ADMIN_ROLE_ID])
        );
    }

    #[test]
    fn self_assignment_rejects_updates_and_accepts_the_current_set() {
        let actor = Uuid::from_u128(1);
        let previous = normalize(vec![ADMIN_ROLE_ID]);
        let desired = normalize(vec![ADMIN_ROLE_ID, Uuid::from_u128(100)]);
        let facts = AdminFacts {
            target_admin: true,
            other_active_admin: true,
        };
        assert!(matches!(
            assignment_changes(actor, actor, &previous, &desired, true, &facts),
            Err(ManagementError::Conflict)
        ));
        assert!(matches!(
            assignment_changes(actor, actor, &previous, &previous, true, &facts),
            Ok(false)
        ));
    }

    #[test]
    fn only_removal_of_an_active_final_admin_conflicts() {
        let actor = Uuid::from_u128(1);
        let target = Uuid::from_u128(2);
        let previous = normalize(vec![ADMIN_ROLE_ID]);
        let desired = normalize(vec![]);
        for (target_active, other_active_admin, conflicts) in [
            (true, false, true),
            (true, true, false),
            (false, false, false),
        ] {
            let facts = AdminFacts {
                target_admin: true,
                other_active_admin,
            };
            let result =
                assignment_changes(actor, target, &previous, &desired, target_active, &facts);
            assert_eq!(matches!(result, Err(ManagementError::Conflict)), conflicts);
        }
    }
}
