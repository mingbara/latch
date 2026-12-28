//! Account data available to application services.

mod model;
mod postgres;

pub(crate) use model::User;
pub(crate) use postgres::insert;
