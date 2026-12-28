//! Storage contract for the user role assignment use case.

use std::{future::Future, time::Instant};

use uuid::Uuid;

use super::ManagementError;

/// Atomically replace a user's assignments after verifying current authorization.
pub(crate) trait UserRoleStore {
    /// Retain the default User role and check the entire normalized set before writing.
    fn replace_roles(
        &self,
        actor: Uuid,
        target: Uuid,
        role_ids: Vec<Uuid>,
        deadline: Instant,
    ) -> impl Future<Output = Result<(), ManagementError>> + Send;
}
