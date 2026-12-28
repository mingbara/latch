//! Subprocess checks for server configuration diagnostics.

use std::process::Command;

#[test]
fn invalid_configuration_does_not_log_database_url_parameters() -> std::io::Result<()> {
    let output = Command::new(env!("CARGO_BIN_EXE_server"))
        .env_clear()
        .env("RUST_LOG", "trace")
        .env(
            "DATABASE_URL",
            "postgres://localhost/latch_test?token=private-test-marker",
        )
        .output()?;
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stdout.contains("APP_ORIGIN is required") || stderr.contains("APP_ORIGIN is required"));
    assert!(!stdout.contains("private-test-marker"));
    assert!(!stderr.contains("private-test-marker"));
    Ok(())
}
