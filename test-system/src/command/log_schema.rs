//! Tests that the daemon's log files match their schema.
//!
//! Placeholder: this test is not implemented yet.

/// Command-line arguments for the `log-schema` test.
#[derive(Debug, clap::Args)]
pub struct Args {}

/// Run the `log-schema` test.
///
/// Exits the process with status 1, since the test is not implemented yet.
pub fn run(_args: &Args) {
    eprintln!("`log-schema` is not implemented yet.");
    std::process::exit(1);
}
