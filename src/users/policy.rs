//! Pure account activity decisions under the administrator lock.

use super::model::SetStatus;
use crate::roles::{AdminFacts, ManagementError, assignment::protect_active_admin};

/// Decide whether the activity flag changes and reject protected transitions.
pub(super) fn status_changes(
    command: &SetStatus,
    current: bool,
    facts: &AdminFacts,
) -> Result<bool, ManagementError> {
    if command.active == current {
        return Ok(false);
    }
    if !command.active {
        if command.actor == command.target {
            return Err(ManagementError::Conflict);
        }
        protect_active_admin(facts, current)?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    //! Check status rules without a database.

    use uuid::Uuid;

    use super::*;

    #[test]
    fn idempotent_status_updates_leave_the_account_unchanged() {
        let actor = Uuid::from_u128(1);
        let facts = AdminFacts {
            target_admin: true,
            other_active_admin: false,
        };
        for active in [false, true] {
            let command = SetStatus {
                actor,
                target: actor,
                active,
            };
            assert!(matches!(
                status_changes(&command, active, &facts),
                Ok(false)
            ));
        }
    }

    #[test]
    fn a_change_cannot_disable_self_or_the_last_active_admin() {
        let actor = Uuid::from_u128(1);
        let target = Uuid::from_u128(2);
        let last = AdminFacts {
            target_admin: true,
            other_active_admin: false,
        };
        for target in [actor, target] {
            let command = SetStatus {
                actor,
                target,
                active: false,
            };
            assert!(matches!(
                status_changes(&command, true, &last),
                Err(ManagementError::Conflict)
            ));
        }
        let command = SetStatus {
            actor,
            target,
            active: false,
        };
        let another = AdminFacts {
            target_admin: true,
            other_active_admin: true,
        };
        assert!(matches!(status_changes(&command, true, &another), Ok(true)));
    }

    #[test]
    fn enabling_an_account_is_allowed_without_an_active_admin_on_the_target() {
        let command = SetStatus {
            actor: Uuid::from_u128(1),
            target: Uuid::from_u128(2),
            active: true,
        };
        let facts = AdminFacts {
            target_admin: true,
            other_active_admin: false,
        };
        assert!(matches!(status_changes(&command, false, &facts), Ok(true)));
    }
}
