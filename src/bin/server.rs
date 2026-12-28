//! Latch HTTP server and standalone schema migration command.

use std::{env, process::ExitCode};

use latch::{app, config::Config};
use tracing_subscriber::{
    EnvFilter, Layer, filter::filter_fn, layer::SubscriberExt, util::SubscriberInitExt,
};

/// Configure application-only tracing and dispatch the server or migration command.
///
/// Invalid arguments and startup failures produce a nonzero exit status.
#[tokio::main]
async fn main() -> ExitCode {
    let level = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    // Dependencies can attach configuration values and request data to their events.
    let application_targets = filter_fn(|metadata| {
        matches!(
            metadata.target().split("::").next(),
            Some("latch" | "server")
        )
    });
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_filter(application_targets))
        .with(level)
        .init();

    let mut args = env::args_os().skip(1);
    let result = match (args.next(), args.next()) {
        (None, None) => match Config::from_env() {
            Ok(config) => app::serve(config).await,
            Err(error) => Err(error.into()),
        },
        (Some(argument), None) if argument == "--migrate" => app::migrate().await,
        _ => {
            eprintln!("Usage: server [--migrate]");
            return ExitCode::FAILURE;
        }
    };
    if let Err(error) = result {
        tracing::error!(%error, "server command failed");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
