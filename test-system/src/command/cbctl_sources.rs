//! Tests for the `cbctl sources` command.
//!
//! Placeholder: this test is not implemented yet.

/// Command-line arguments for the `cbctl-sources` test.
#[derive(Debug, clap::Args)]
pub struct Args {}

/// Run the `cbctl-sources` test.
///
/// # Errors
///
/// Always returns an error, since the test is not implemented yet.
pub fn run(_args: &Args) -> anyhow::Result<()> {
    anyhow::bail!("`cbctl-sources` is not implemented yet")
}
