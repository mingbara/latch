//! Standalone command for bootstrapping an administrator from an existing account.

use std::{env, process::ExitCode};

use latch::{app, roles::BootstrapOutcome};
use tracing_subscriber::{
    EnvFilter, Layer, filter::filter_fn, layer::SubscriberExt, util::SubscriberInitExt,
};
use uuid::Uuid;

/// Parses one user UUID, configures safe diagnostics, and runs initialization.
#[tokio::main]
async fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let (Some(argument), None) = (args.next(), args.next()) else {
        eprintln!("Usage: bootstrap-admin <user-uuid>");
        return ExitCode::FAILURE;
    };
    let Some(user_id) = argument
        .to_str()
        .and_then(|value| Uuid::parse_str(value).ok())
    else {
        eprintln!("The target user must be a UUID.");
        return ExitCode::FAILURE;
    };

    let level = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let application_targets =
        filter_fn(|metadata| matches!(metadata.target().split("::").next(), Some("latch")));
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_filter(application_targets))
        .with(level)
        .init();

    match app::bootstrap_admin(user_id).await {
        Ok(BootstrapOutcome::Promoted) => {
            println!("Administrator assigned.");
            ExitCode::SUCCESS
        }
        Ok(BootstrapOutcome::AlreadyAdmin) => {
            println!("The target user is already an administrator.");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("Administrator initialization failed: {error}");
            ExitCode::FAILURE
        }
    }
}
