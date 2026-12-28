//! Atomic administrator initialization use case and its persistence contract.

use std::time::Instant;

use uuid::Uuid;

use super::{BootstrapError, BootstrapOutcome};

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
