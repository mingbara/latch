//! Role projections, management commands and locked administrator facts.

use uuid::Uuid;

/// The public fields of a role.
pub(crate) struct Role {
    /// The role identifier.
    pub(super) id: Uuid,
    /// The role's display name.
    pub(super) name: String,
    /// The optional role description.
    pub(super) description: Option<String>,
    /// Whether the role is one of the fixed built-ins.
    pub(super) is_builtin: bool,
}

/// A role and its assigned permission IDs from one snapshot.
pub(crate) struct RoleDetail {
    /// The public role fields.
    pub(super) role: Role,
    /// The assigned permission UUIDs in ascending order.
    pub(super) permission_ids: Vec<Uuid>,
}

/// The result of a successful administrator bootstrap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootstrapOutcome {
    /// The target was assigned the Admin role.
    Promoted,
    /// The active target already holds the Admin role.
    AlreadyAdmin,
}

/// The committed account and assignment state used by bootstrap policy.
pub(super) struct BootstrapState {
    /// Whether the target is active, or absence when the account does not exist.
    pub(super) target_active: Option<bool>,
    /// Whether the target already holds the Admin role.
    pub(super) target_admin: bool,
    /// Whether another active account holds the Admin role.
    pub(super) other_active_admin: bool,
}

/// Assignment facts for policies that must protect an active administrator.
pub(crate) struct AdminFacts {
    /// Whether the target holds the built-in Admin role.
    pub(crate) target_admin: bool,
    /// Whether another active user holds the built-in Admin role.
    pub(crate) other_active_admin: bool,
}

/// A management result and whether producing it changed persisted state.
pub(crate) struct Mutation<T> {
    /// The operation's result.
    pub(crate) value: T,
    /// Whether the transaction must commit a change before reporting success.
    pub(crate) changed: bool,
}

/// Validated name and description for a new custom role.
pub(crate) struct NewRole {
    /// A role ID generated once before any transaction retry.
    pub(super) id: Uuid,
    /// The normalized display name.
    pub(super) name: String,
    /// An optional description.
    pub(super) description: Option<String>,
}

/// Validated changes to an existing role.
pub(crate) struct RolePatch {
    /// The target role.
    pub(super) id: Uuid,
    /// The normalized display name, when provided.
    pub(super) name: Option<String>,
    /// A description to set or clear, when provided.
    pub(super) description: Option<Option<String>>,
}

/// Requested role operations after HTTP input validation.
pub(crate) enum RoleWrite {
    /// Create a custom role.
    Create(NewRole),
    /// Update custom role metadata.
    Update(RolePatch),
    /// Delete an unused custom role.
    Delete(Uuid),
    /// Replace all delegated grants on a custom role.
    ReplacePermissions {
        /// The target role.
        id: Uuid,
        /// Sorted, unique IDs requested by the operator.
        permission_ids: Vec<Uuid>,
    },
}

/// The assignment IDs changed by a committed replacement.
#[derive(Default)]
pub(super) struct AssignmentDifference {
    /// Previously absent role IDs assigned to the user.
    pub(super) added: Vec<Uuid>,
    /// Previously assigned role IDs removed from the user.
    pub(super) removed: Vec<Uuid>,
}

/// A complete replacement of the target user's role assignments.
pub(super) struct ReplaceUserRoles {
    /// The authenticated administrator requesting the replacement.
    pub(super) actor: Uuid,
    /// The user whose role assignments may change.
    pub(super) target: Uuid,
    /// The deduplicated desired roles, including the built-in User role.
    pub(super) desired: std::collections::BTreeSet<Uuid>,
}

/// A role response and the optional audit difference produced by its transaction.
pub(super) struct RoleWriteResult {
    /// Public projection for creation or metadata updates.
    pub(super) role: Option<Role>,
    /// An audit difference for a changed result.
    pub(super) change: Option<RoleChange>,
}

/// The persisted change to report after commit.
pub(super) enum RoleChange {
    /// A custom role was created.
    Created,
    /// A custom role was deleted.
    Deleted,
    /// One or both metadata fields changed.
    Metadata {
        /// Whether the display name changed.
        name_changed: bool,
        /// Whether the description changed.
        description_changed: bool,
    },
    /// The custom role's permission assignments changed.
    Permissions {
        /// Newly granted permission IDs.
        added: Vec<Uuid>,
        /// Removed permission IDs.
        removed: Vec<Uuid>,
    },
}
