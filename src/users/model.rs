//! Account data shared with application services.

use time::OffsetDateTime;
use uuid::Uuid;

/// An account projection for application use without credential or session state.
pub(crate) struct User {
    /// The stable account identifier.
    pub(crate) id: Uuid,
    /// The normalized login email.
    pub(crate) email: String,
    /// Whether the account can authenticate.
    pub(crate) is_active: bool,
    /// When the account was created.
    pub(crate) created_at: OffsetDateTime,
    /// When the account was last updated.
    pub(crate) updated_at: OffsetDateTime,
}
