//! Normalize role replacements before invoking atomic persistence.

use std::{future::Future, time::Instant};

use uuid::Uuid;

use super::{ManagementError, model::ReplaceUserRoles};

/// Atomically replace a user's assignments after verifying current authorization.
pub(crate) trait UserRoleStore {
    /// Check that the complete desired set exists and protects active administrators.
    ///
    /// Return any policy or persistence error without reporting a committed change.
    fn replace_roles(
        &self,
        command: ReplaceUserRoles,
        deadline: Instant,
    ) -> impl Future<Output = Result<(), ManagementError>> + Send;
}

/// Normalize the requested IDs and invoke the atomic replacement port.
///
/// # Errors
///
/// Returns authorization, validation, and persistence errors from the port.
pub(crate) async fn replace_user_roles(
    store: &impl UserRoleStore,
    actor: Uuid,
    target: Uuid,
    role_ids: Vec<Uuid>,
    deadline: Instant,
) -> Result<(), ManagementError> {
    let command = ReplaceUserRoles::new(actor, target, role_ids);
    store.replace_roles(command, deadline).await
}

#[cfg(test)]
mod tests {
    //! Verify the normalized command presented to persistence.

    use std::collections::BTreeSet;

    use super::*;
    use crate::roles::{ADMIN_ROLE_ID, USER_ROLE_ID};

    /// Compares the command with the expected desired roles.
    struct CheckingStore(
        /// The roles the persistence port should receive.
        BTreeSet<Uuid>,
    );

    /// Checks the desired set without looking up roles in a database.
    impl UserRoleStore for CheckingStore {
        /// Checks that the invariant holds for inputs supplied to the service.
        async fn replace_roles(
            &self,
            command: ReplaceUserRoles,
            _deadline: Instant,
        ) -> Result<(), ManagementError> {
            assert_eq!(command.actor, Uuid::from_u128(10));
            assert_eq!(command.target, Uuid::from_u128(20));
            assert_eq!(command.desired(), &self.0);
            Ok(())
        }
    }

    #[tokio::test]
    async fn replacement_port_receives_deduplicated_roles_and_retains_default() {
        for (requested, expected) in [
            (vec![], BTreeSet::from([USER_ROLE_ID])),
            (
                vec![ADMIN_ROLE_ID, ADMIN_ROLE_ID],
                BTreeSet::from([USER_ROLE_ID, ADMIN_ROLE_ID]),
            ),
        ] {
            replace_user_roles(
                &CheckingStore(expected),
                Uuid::from_u128(10),
                Uuid::from_u128(20),
                requested,
                Instant::now(),
            )
            .await
            .expect("normalized command accepted");
        }
    }
}
