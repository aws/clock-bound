//! Tests that exercise ClockBound daemon components in-process.
//!
//! Each test is a subcommand of the `test-daemon-component` binary. Its logic lives in
//! [`command`], one module per subcommand.
pub mod command;
