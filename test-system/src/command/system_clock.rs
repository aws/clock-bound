//! Tests for how the daemon interacts with the system clock.
//!
//! Placeholder: this test is not implemented yet.

/// Command-line arguments for the `system-clock` test.
#[derive(Debug, clap::Args)]
pub struct Args {}

/// Run the `system-clock` test.
///
/// # Errors
///
/// Always returns an error, since the test is not implemented yet.
pub fn run(_args: &Args) -> anyhow::Result<()> {
    anyhow::bail!("`system-clock` is not implemented yet")
}
