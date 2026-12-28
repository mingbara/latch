//! Account data available to application services and the authorized directory.

mod dto;
mod http;
mod model;
mod postgres;
mod query;

pub(crate) use dto::UserResponse;
pub(crate) use http::{detail, list};
pub(crate) use model::{Credentials, User};
pub(crate) use postgres::{
    PgUsers, active_password_hash, credentials, insert, is_current, replace_password,
};
