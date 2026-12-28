use std::process::ExitCode;

fn main() -> ExitCode {
    eprintln!("Administrator initialization is unavailable until RBAC is implemented.");
    ExitCode::FAILURE
}
