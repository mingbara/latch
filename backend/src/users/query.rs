//! Storage contract for authorized user directory reads.

use std::future::Future;
use uuid::Uuid;

use super::{User, model::UserDetail};
use crate::query::{PageWindow, QueryUnavailable};

/// Read public account projections without accessing credential fields.
pub(crate) trait UserQueries {
    /// Read a page of accounts and the total from one snapshot.
    fn page(
        &self,
        window: &PageWindow,
    ) -> impl Future<Output = Result<(Vec<User>, i64), QueryUnavailable>> + Send;

    /// Read an account and its assignment IDs, or return absence.
    fn detail(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<UserDetail>, QueryUnavailable>> + Send;
}
