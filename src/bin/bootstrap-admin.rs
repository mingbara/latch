//! Reserved command for bootstrapping the first administrator.

use std::process::ExitCode;

/// Report that administrator initialization is unavailable and exit unsuccessfully.
fn main() -> ExitCode {
    eprintln!("Administrator initialization is unavailable until RBAC is implemented.");
    ExitCode::FAILURE
}
