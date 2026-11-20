//! Tests that run against a ClockBound daemon through its client and system interfaces.
//!
//! Each test is a subcommand of the `test-system` binary. Its logic lives in
//! [`command`], one module per subcommand.
pub mod command;
pub mod runtime;
