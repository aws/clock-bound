//! Subcommands of the `test-daemon-component` binary, one module per test.
use clap::Subcommand;

pub mod adjust_clock;
pub mod amazon_time_sync;
pub mod ntp_socket;
pub mod ntp_source;
pub mod phc;
pub mod pool;
pub mod vmclock;

/// Every test this binary can run.
#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Validate that `ClockAdjust` steers `CLOCK_REALTIME` as expected.
    AdjustClock,
    /// Sample NTP packets from the Amazon Time Sync Service and check the polling rate.
    AmazonTimeSync,
    /// Check that `ConnectedSocket` connects UDP sockets without an explicit bind.
    NtpSocket,
    /// Sample NTP packets from a custom NTP server.
    NtpSource,
    /// Sample the PHC and check the polling rate.
    Phc,
    /// Exercise the daemon's IO loop for DNS-backed NTP pools.
    Pool(pool::Args),
    /// Sample from the vmclock shared memory file.
    Vmclock,
}
