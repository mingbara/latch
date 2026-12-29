//! Print the versioned OpenAPI contract without server settings or a database.

use std::io::{self, Write};

/// Write the pretty-printed contract and its trailing newline to standard output.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    io::stdout()
        .lock()
        .write_all(latch::app::openapi_json()?.as_bytes())?;
    Ok(())
}
