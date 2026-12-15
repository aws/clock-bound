//! Tests for the ClockBound 3.x client API against a real daemon.
//!
//! Stops chronyd, then checks in order that:
//!
//! 1. `Client::new` fails before the daemon has ever run.
//! 2. `Client::new` succeeds once the daemon has started, within a startup grace period.
//! 3. While the daemon runs, reads return [`ClockStatus::Synchronized`].
//! 4. After the daemon is stopped, reads keep succeeding and keep returning
//!    [`ClockStatus::Synchronized`] until they return [`ClockStatus::FreeRunning`]. That must
//!    happen within 60 seconds of the stop.
//! 5. After the daemon is started again, reads on that same client return
//!    [`ClockStatus::Synchronized`].
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use clap::Parser;
use clock_bound::{Client, ClockStatus, OpenError, OpenErrorKind};
use tracing::info;

use crate::runtime::{
    ClockboundOptions, RuntimeArgs, clean_clockbound_environment, spawn_clockbound, stop_chronyd,
};

/// Time allowed after the daemon starts for the client to be intialized.
const STARTUP_GRACE_PERIOD: Duration = Duration::from_secs(2);
/// Upper bound on time for client to report `FreeRunning` after shutting down the daemon.
/// `FREE_RUNNING` may be encountered sooner since it is aligned with `last_update_time` + 60s.
const FREE_RUNNING_GRACE_PERIOD: Duration = Duration::from_secs(60);
/// Interval between sequential client reads.
const READ_INTERVAL: Duration = Duration::from_millis(100);
/// Number of client reads made during a repeated check.
const READ_COUNT: u32 = 20;

/// Arguments of the `v3-client` subcommand.
#[derive(Debug, Parser)]
pub struct Args {
    /// Path to the `clockbound` binary.
    #[clap(long, default_value = "target/release/clockbound")]
    clockbound: PathBuf,
    /// Configuration file for the ClockBound daemon.
    #[clap(long)]
    configuration: Option<PathBuf>,
    /// Run the ClockBound daemon with `--verbose`.
    #[clap(long)]
    verbose: bool,
    /// Log directory of the daemon. Removed, with everything in it, before the test starts.
    #[clap(long, default_value = "/var/log/clockbound")]
    log_directory: PathBuf,
    #[clap(flatten)]
    runtime: RuntimeArgs,
}

/// Run the test.
///
/// # Errors
///
/// Returns an error if a check fails, or if chronyd or ClockBound cannot be controlled.
/// ClockBound is stopped and chronyd started again in every case.
pub fn run(args: &Args) -> Result<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("failed to build the Tokio runtime")?
        .block_on(run_test(args))
}

async fn run_test(args: &Args) -> Result<()> {
    // Declared first so it is dropped last: chronyd starts after ClockBound has stopped.
    let chronyd = stop_chronyd(args.runtime.restore_policy())?;
    clean_clockbound_environment(&args.log_directory)?;

    let mut options = ClockboundOptions::new(&args.clockbound);
    options.verbose = args.verbose;
    options.configuration.clone_from(&args.configuration);
    options
        .log_file
        .clone_from(&args.runtime.clockbound_log_file);

    match new_client() {
        Ok(_) => bail!("Client::new succeeded before the daemon runs for the first time."),
        Err(error) if error.kind() == OpenErrorKind::SegmentNotInitialized => {}
        Err(error) => bail!(
            "Client::new expected to fail with `SegmentNotInitialized`, but instead failed with: {error:?}"
        ),
    }

    let clockbound = spawn_clockbound(&chronyd, &options)?;
    let mut client = match wait_for_client(STARTUP_GRACE_PERIOD, READ_INTERVAL).await {
        Ok(client) => client,
        Err(error) if error.kind() == OpenErrorKind::SegmentNotInitialized => bail!(
            "no client could be created within {STARTUP_GRACE_PERIOD:?} of the daemon starting: {error:?}"
        ),
        Err(error) => bail!(
            "Client::new expected to fail only with `SegmentNotInitialized` while the daemon starts, but instead failed with: {error:?}"
        ),
    };

    // This can fail if a live migration occurs at the same time.
    // But the risk of this should be relatively low.
    read_repeatedly(
        &mut client,
        READ_COUNT,
        READ_INTERVAL,
        ClockStatus::Synchronized,
    )
    .await
    .context("the client did not stay synchronized while the daemon ran")?;

    clockbound.shutdown().await?;
    wait_for_status(
        &mut client,
        ClockStatus::Synchronized,
        ClockStatus::FreeRunning,
        READ_INTERVAL,
        FREE_RUNNING_GRACE_PERIOD,
    )
    .await
    .context("the client did not report FreeRunning after the daemon stopped")?;

    let clockbound = spawn_clockbound(&chronyd, &options)?;
    tokio::time::sleep(STARTUP_GRACE_PERIOD).await;
    read_repeatedly(
        &mut client,
        READ_COUNT,
        READ_INTERVAL,
        ClockStatus::Synchronized,
    )
    .await
    .context("the existing client did not resynchronize after the daemon restarted")?;

    clockbound.shutdown().await
}

/// Creates a client, retrying every `interval` while the segment is not initialized, until
/// `grace_period` has passed.
///
/// # Errors
///
/// Returns the last error from [`Client::new`]: a [`OpenErrorKind::SegmentNotInitialized`] once the
/// grace period has passed, or any other error immediately.
async fn wait_for_client(grace_period: Duration, interval: Duration) -> Result<Client, OpenError> {
    let deadline = Instant::now() + grace_period;
    loop {
        match new_client() {
            Err(error)
                if error.kind() == OpenErrorKind::SegmentNotInitialized
                    && Instant::now() < deadline =>
            {
                tokio::time::sleep(interval).await;
            }
            result => return result,
        }
    }
}

/// Polls every `interval` until the client reports `target`. The reads must succeed, and report
/// `pending` until then.
///
/// A `pending` read is a failure once `grace_period` has passed since this was called. Any other
/// clock status is a failure right away.
async fn wait_for_status(
    client: &mut Client,
    pending: ClockStatus,
    target: ClockStatus,
    interval: Duration,
    grace_period: Duration,
) -> Result<()> {
    let started = Instant::now();
    loop {
        let window = client
            .now()
            .map_err(|error| anyhow!("a read failed while waiting for {target:?}: {error:?}"))?;
        let elapsed = started.elapsed();
        let status = window.clock_status();
        if status == target {
            info!("client reported {target:?} after {elapsed:?}");
            return Ok(());
        }
        if status != pending {
            bail!(
                "the client reported {status:?} after {elapsed:?}, expected {pending:?} or {target:?}"
            );
        }
        if elapsed >= grace_period {
            bail!(
                "the client was still {pending:?} after {elapsed:?}, expected {target:?} within {grace_period:?}"
            );
        }
        tokio::time::sleep(interval).await;
    }
}

/// Reads `count` times, `interval` apart, returning early on the first error, or on a clock
/// status other than `expected`.
async fn read_repeatedly(
    client: &mut Client,
    count: u32,
    interval: Duration,
    expected: ClockStatus,
) -> Result<()> {
    let start = Instant::now();
    for read in 1..=count {
        let window = client
            .now()
            .map_err(|error| anyhow!("read {read} of {count} failed: {error:?}"))?;
        if window.clock_status() != expected {
            bail!(
                "read {read} of {count} reported {:?}, expected {expected:?}",
                window.clock_status()
            );
        }
        tokio::time::sleep(interval).await;
    }
    info!(
        "client reported {expected:?} for {count} reads over {:?}",
        start.elapsed()
    );
    Ok(())
}

/// Creates a client with [`Client::new`], logging the outcome.
fn new_client() -> Result<Client, OpenError> {
    let result = Client::new();
    match &result {
        Ok(_) => info!("client created"),
        Err(error) => info!(%error, "client creation failed"),
    }
    result
}
