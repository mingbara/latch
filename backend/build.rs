//! Cargo rebuild tracking for the SQL files embedded by SQLx.

/// Invalidate the build when a business migration is added or edited.
fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
