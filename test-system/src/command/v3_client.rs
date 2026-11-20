//! Tests for the ClockBound 3.x client API.
//!
//! Placeholder: this test is not implemented yet.

/// Command-line arguments for the `v3-client` test.
#[derive(Debug, clap::Args)]
pub struct Args {}

/// Run the `v3-client` test.
///
/// # Errors
///
/// Always returns an error, since the test is not implemented yet.
pub fn run(_args: &Args) -> anyhow::Result<()> {
    anyhow::bail!("`v3-client` is not implemented yet")
}
