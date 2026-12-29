//! Latch HTTP server and standalone schema migration command.

use std::{env, process::ExitCode};

use latch::{app, config::Config};

mod support;

/// Operations supported by the server binary.
enum Command {
    /// Start the HTTP server with validated environment settings.
    Serve,
    /// Apply database and session schema migrations.
    Migrate,
}

/// Start tracing before the Tokio runtime and flush queued diagnostics after it stops.
fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let command = match (args.next(), args.next()) {
        (None, None) => Command::Serve,
        (Some(argument), None) if argument == "--migrate" => Command::Migrate,
        _ => {
            eprintln!("Usage: server [--migrate]");
            return ExitCode::FAILURE;
        }
    };
    let logs = match support::init_logging() {
        Ok(logs) => logs,
        Err(error) => {
            eprintln!("Could not start log output: {error}");
            return ExitCode::FAILURE;
        }
    };
    let result = run(command);
    logs.finish(None);
    result
}

/// Dispatch the server or migration command.
///
/// Startup and migration failures produce a nonzero exit status.
#[tokio::main]
async fn run(command: Command) -> ExitCode {
    let result = match command {
        Command::Serve => match Config::from_env() {
            Ok(config) => app::serve(config).await,
            Err(error) => Err(error.into()),
        },
        Command::Migrate => app::migrate().await,
    };
    if let Err(error) = result {
        tracing::error!(%error, "server command failed");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
