//! Tests for the `cbctl waitsync` command.
//!
//! Placeholder: this test is not implemented yet.

/// Command-line arguments for the `cbctl-waitsync` test.
#[derive(Debug, clap::Args)]
pub struct Args {}

/// Run the `cbctl-waitsync` test.
///
/// Exits the process with status 1, since the test is not implemented yet.
pub fn run(_args: &Args) {
    eprintln!("`cbctl-waitsync` is not implemented yet.");
    std::process::exit(1);
}
