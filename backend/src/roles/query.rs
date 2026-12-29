//! Storage contract for authorized role directory reads.

use std::future::Future;
use uuid::Uuid;

use super::model::{Role, RoleDetail};
use crate::query::{PageWindow, QueryUnavailable};

/// Read public role data and explicit permission assignments.
pub(crate) trait RoleQueries {
    /// Read a page of roles and the total from one snapshot.
    fn page(
        &self,
        window: &PageWindow,
    ) -> impl Future<Output = Result<(Vec<Role>, i64), QueryUnavailable>> + Send;

    /// Read a role and its permission IDs, or return absence.
    fn detail(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<RoleDetail>, QueryUnavailable>> + Send;
}
