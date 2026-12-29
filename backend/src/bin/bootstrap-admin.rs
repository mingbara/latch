//! Standalone command for bootstrapping an administrator from an existing account.

use std::{env, process::ExitCode};

use latch::{app, app::BootstrapCommandError, roles::BootstrapOutcome};
use uuid::Uuid;

mod support;

/// Parses one user UUID, configures safe diagnostics, and runs initialization.
fn main() -> ExitCode {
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

    let logs = match support::init_logging() {
        Ok(logs) => logs,
        Err(error) => {
            eprintln!("Could not start log output: {error}");
            return ExitCode::FAILURE;
        }
    };
    match run(user_id) {
        Ok(BootstrapOutcome::Promoted) => {
            logs.finish(Some("Administrator assigned.\n"));
            ExitCode::SUCCESS
        }
        Ok(BootstrapOutcome::AlreadyAdmin) => {
            logs.finish(Some("The target user is already an administrator.\n"));
            ExitCode::SUCCESS
        }
        Err(error) => {
            logs.finish(None);
            eprintln!("Administrator initialization failed: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Run administrator initialization using the Tokio runtime.
#[tokio::main]
async fn run(user_id: Uuid) -> Result<BootstrapOutcome, BootstrapCommandError> {
    app::bootstrap_admin(user_id).await
}
