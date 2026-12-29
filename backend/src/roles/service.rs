//! Administrator initialization and role management use cases and storage contracts.

use std::{future::Future, time::Instant};

use uuid::Uuid;

use super::{
    BootstrapError, BootstrapOutcome, ManagementError,
    model::{NewRole, Role, RolePatch, RoleWrite},
    policy,
};

/// Persists administrator initialization after locking the built-in Admin role.
pub(crate) trait BootstrapStore {
    /// Promotes an eligible active user or confirms their existing Admin assignment.
    ///
    /// The store serializes the policy check and assignment in the same transaction.
    ///
    /// # Errors
    ///
    /// Returns the policy rejection or an unavailable or unconfirmed write.
    async fn promote(
        &self,
        user_id: Uuid,
        deadline: Instant,
    ) -> Result<BootstrapOutcome, BootstrapError>;
}

/// Initializes the built-in Admin assignment within the supplied deadline.
///
/// # Errors
///
/// Propagates the store's policy rejection or write failure.
pub(crate) async fn bootstrap_admin(
    store: &impl BootstrapStore,
    user_id: Uuid,
    deadline: Instant,
) -> Result<BootstrapOutcome, BootstrapError> {
    store.promote(user_id, deadline).await
}

/// Applies authorized role management commands atomically.
pub(crate) trait RoleManagement {
    /// Write a role and return its public projection for creation and metadata changes.
    fn write(
        &self,
        actor: Uuid,
        command: RoleWrite,
        deadline: Instant,
    ) -> impl Future<Output = Result<Option<Role>, ManagementError>> + Send;
}

/// Validate and persist a new custom role.
pub(super) async fn create(
    store: &impl RoleManagement,
    actor: Uuid,
    name: &str,
    description: Option<String>,
    deadline: Instant,
) -> Result<Role, ManagementError> {
    if let Some(description) = &description {
        policy::role_description(description)?;
    }
    let command = RoleWrite::Create(NewRole {
        id: Uuid::new_v4(),
        name: policy::role_name(name)?,
        description,
    });
    store
        .write(actor, command, deadline)
        .await?
        .ok_or(ManagementError::Unavailable)
}

/// Validate and apply only the supplied metadata fields.
pub(super) async fn update(
    store: &impl RoleManagement,
    actor: Uuid,
    id: Uuid,
    name: Option<String>,
    description: Option<Option<String>>,
    deadline: Instant,
) -> Result<Role, ManagementError> {
    if name.is_none() && description.is_none() {
        return Err(ManagementError::Invalid);
    }
    if let Some(Some(description)) = &description {
        policy::role_description(description)?;
    }
    let command = RoleWrite::Update(RolePatch {
        id,
        name: name.as_deref().map(policy::role_name).transpose()?,
        description,
    });
    store
        .write(actor, command, deadline)
        .await?
        .ok_or(ManagementError::Unavailable)
}

/// Delete an unused custom role.
pub(super) async fn delete(
    store: &impl RoleManagement,
    actor: Uuid,
    id: Uuid,
    deadline: Instant,
) -> Result<(), ManagementError> {
    store
        .write(actor, RoleWrite::Delete(id), deadline)
        .await
        .map(drop)
}

/// Replace the target's permission assignments with the normalized requested set.
pub(super) async fn replace_permissions(
    store: &impl RoleManagement,
    actor: Uuid,
    id: Uuid,
    mut permission_ids: Vec<Uuid>,
    deadline: Instant,
) -> Result<(), ManagementError> {
    permission_ids.sort_unstable();
    permission_ids.dedup();
    store
        .write(
            actor,
            RoleWrite::ReplacePermissions { id, permission_ids },
            deadline,
        )
        .await
        .map(drop)
}
