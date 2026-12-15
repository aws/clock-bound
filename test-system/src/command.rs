//! Subcommands of the `test-system` binary, one module per test.

use clap::Subcommand;

pub mod cbctl_sources;
pub mod cbctl_status;
pub mod cbctl_waitsync;
pub mod configuration;
pub mod log_schema;
pub mod runtime_demo;
pub mod shmv3_error_bound_validation;
pub mod system_clock;
pub mod v2_client;
pub mod v2_client_migration;
pub mod v3_client;

/// Every test this binary can run.
#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Test the `cbctl sources` command against a daemon that the test starts itself.
    CbctlSources(cbctl_sources::Args),
    /// Test the `cbctl status` command.
    CbctlStatus(cbctl_status::Args),
    /// Test the `cbctl waitsync` command.
    CbctlWaitsync(cbctl_waitsync::Args),
    /// Validate ClockBound daemon configuration handling.
    Configuration(configuration::Args),
    /// Validate the daemon's log files against their schema. Not implemented yet.
    LogSchema(log_schema::Args),
    /// Validate ClockBound SHM bounds vs system clock.
    Shmv3ErrorBoundValidation(shmv3_error_bound_validation::Args),
    /// Test how the daemon corrects the system clock at startup: it steps large offsets and
    /// slews small ones.
    SystemClock(system_clock::Args),
    /// Stop chronyd, run ClockBound, show `cbctl status`, then restore chronyd.
    RuntimeDemo(runtime_demo::Args),
    /// Test the published ClockBound 2.x client crate across daemon start, stop, and restart.
    V2Client(v2_client::Args),
    /// Read the clock through the ClockBound 2.x client API names.
    V2ClientMigration,
    /// Test the ClockBound 3.x client API across daemon start, stop, and restart.
    V3Client(v3_client::Args),
}
