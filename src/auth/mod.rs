//! Account registration and its HTTP boundary.

mod dto;
mod error;
mod http;
mod model;
mod password;
mod policy;
mod postgres;
mod service;

pub(crate) use http::{REGISTER_PATH, router};
pub(crate) use password::PasswordHasher;
pub(crate) use postgres::PgRegistration;
