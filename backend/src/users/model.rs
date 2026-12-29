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

/// The account snapshot consumed by the login credential check.
pub(crate) struct Credentials {
    /// The account whose password was retrieved.
    pub(crate) user_id: Uuid,
    /// The login version paired with the password at lookup time.
    pub(crate) auth_version: i64,
    /// The stored PHC string.
    pub(crate) password_hash: String,
}

/// A public account and its assigned roles from one database snapshot.
pub(crate) struct UserDetail {
    /// The account's public fields.
    pub(super) user: User,
    /// The assigned role UUIDs in ascending order.
    pub(super) role_ids: Vec<Uuid>,
}

/// A request to set the activity flag of an existing account.
pub(crate) struct SetStatus {
    /// The authenticated actor issuing the change.
    pub(super) actor: Uuid,
    /// The user whose status may change.
    pub(super) target: Uuid,
    /// The desired activity flag.
    pub(super) active: bool,
}
