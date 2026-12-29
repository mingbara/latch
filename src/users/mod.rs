//! Account data available to application services and the authorized directory.

pub(crate) mod dto;
mod http;
mod model;
mod policy;
mod postgres;
mod query;
mod service;
mod status_postgres;

pub(crate) use dto::UserResponse;
pub(crate) use http::{detail, list, replace_roles, update_status};
pub(crate) use model::{Credentials, User};
pub(crate) use postgres::{
    PgUsers, active_password_hash, credentials, insert, is_current, lock_activity, replace_password,
};
pub(crate) use status_postgres::PgUserStatus;
