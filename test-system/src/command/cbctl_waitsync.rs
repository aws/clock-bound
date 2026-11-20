//! Tests for the `cbctl waitsync` command.
//!
//! Placeholder: this test is not implemented yet.

/// Command-line arguments for the `cbctl-waitsync` test.
#[derive(Debug, clap::Args)]
pub struct Args {}

/// Run the `cbctl-waitsync` test.
///
/// # Errors
///
/// Always returns an error, since the test is not implemented yet.
pub fn run(_args: &Args) -> anyhow::Result<()> {
    anyhow::bail!("`cbctl-waitsync` is not implemented yet")
}
