//! Public role projections and bootstrap decision inputs.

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
