//! Tests for the `cbctl status` command.
//!
//! Placeholder: this test is not implemented yet.

/// Command-line arguments for the `cbctl-status` test.
#[derive(Debug, clap::Args)]
pub struct Args {}

/// Run the `cbctl-status` test.
///
/// # Errors
///
/// Always returns an error, since the test is not implemented yet.
pub fn run(_args: &Args) -> anyhow::Result<()> {
    anyhow::bail!("`cbctl-status` is not implemented yet")
}
