//! Tests for the ClockBound 3.x client API.
//!
//! Placeholder: this test is not implemented yet.

/// Command-line arguments for the `v3-client` test.
#[derive(Debug, clap::Args)]
pub struct Args {}

/// Run the `v3-client` test.
///
/// Exits the process with status 1, since the test is not implemented yet.
pub fn run(_args: &Args) {
    eprintln!("`v3-client` is not implemented yet.");
    std::process::exit(1);
}
