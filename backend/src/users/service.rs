//! Storage contract for the account status use case.

use std::{future::Future, time::Instant};

use super::{User, model::SetStatus};
use crate::roles::ManagementError;

/// Atomically update account status and revoke old sessions when disabling it.
pub(crate) trait UserStatusStore {
    /// Recheck authorization and the final-admin rule inside the write transaction.
    fn set_status(
        &self,
        command: SetStatus,
        deadline: Instant,
    ) -> impl Future<Output = Result<User, ManagementError>> + Send;
}
