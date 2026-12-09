//! Library support for the `cbctl` command line utility.
//!
//! Each `cbctl` command lives in its own module and exposes a `run` function returning an
//! [`ExitCode`](std::process::ExitCode). The `cbctl` binary only defines the command line
//! arguments and calls into these modules.
//!
//! Only built with the `daemon` feature, as `cbctl` is.

mod render;
mod snapshot;
pub mod sources;
pub mod status;
pub mod waitsync;
