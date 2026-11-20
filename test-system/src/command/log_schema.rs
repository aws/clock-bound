//! Tests that the daemon's log files match their schema.
//!
//! Placeholder: this test is not implemented yet.

/// Command-line arguments for the `log-schema` test.
#[derive(Debug, clap::Args)]
pub struct Args {}

/// Run the `log-schema` test.
///
/// # Errors
///
/// Always returns an error, since the test is not implemented yet.
pub fn run(_args: &Args) -> anyhow::Result<()> {
    anyhow::bail!("`log-schema` is not implemented yet")
}
