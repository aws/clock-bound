//! Tests for the `cbctl status` command.
//!
//! Placeholder: this test is not implemented yet.

/// Command-line arguments for the `cbctl-status` test.
#[derive(Debug, clap::Args)]
pub struct Args {}

/// Run the `cbctl-status` test.
///
/// Exits the process with status 1, since the test is not implemented yet.
pub fn run(_args: &Args) {
    eprintln!("`cbctl-status` is not implemented yet.");
    std::process::exit(1);
}
