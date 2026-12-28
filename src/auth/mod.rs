//! Account registration and its HTTP boundary.

mod http;
mod password;
mod postgres;
mod service;

pub(crate) use http::{REGISTER_PATH, router};
