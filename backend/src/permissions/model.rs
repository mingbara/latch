//! The public permission catalog projection.

use uuid::Uuid;

/// One permission declared by the catalog.
pub(crate) struct Permission {
    /// The stable permission identifier.
    pub(super) id: Uuid,
    /// The code used in authorization checks.
    pub(super) name: String,
    /// The optional description.
    pub(super) description: Option<String>,
}
