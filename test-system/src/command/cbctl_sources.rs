//! Tests for the `cbctl sources` command.
//!
//! Placeholder: this test is not implemented yet.

/// Command-line arguments for the `cbctl-sources` test.
#[derive(Debug, clap::Args)]
pub struct Args {}

/// Run the `cbctl-sources` test.
///
/// Exits the process with status 1, since the test is not implemented yet.
pub fn run(_args: &Args) {
    eprintln!("`cbctl-sources` is not implemented yet.");
    std::process::exit(1);
}
