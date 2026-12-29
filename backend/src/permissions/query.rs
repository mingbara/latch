//! Storage contracts for authorization and catalog reads.

use std::future::Future;
use uuid::Uuid;

use super::{PermissionQueryError, model::Permission};

/// Check committed authorization using only the authenticated identifier and required code.
pub(crate) trait EffectivePermissions {
    /// Return whether at least one assigned role grants the code.
    fn allows(
        &self,
        actor: Uuid,
        code: &str,
    ) -> impl Future<Output = Result<bool, PermissionQueryError>> + Send;
}

/// Load the read-only permission catalog.
pub(crate) trait PermissionCatalog {
    /// Read all catalog entries in ascending name order.
    fn catalog(&self)
    -> impl Future<Output = Result<Vec<Permission>, PermissionQueryError>> + Send;
}
