//! Storage-independent permission query failures.

/// The permission store could not complete a read.
#[derive(Debug, thiserror::Error)]
#[error("permission query failed")]
pub struct PermissionQueryError;
