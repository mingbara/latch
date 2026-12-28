//! Account data available to application services.

mod postgres;

pub(crate) use postgres::insert;

use time::OffsetDateTime;
use uuid::Uuid;

pub(crate) struct User {
    pub(crate) id: Uuid,
    pub(crate) email: String,
    pub(crate) is_active: bool,
    pub(crate) created_at: OffsetDateTime,
    pub(crate) updated_at: OffsetDateTime,
}
