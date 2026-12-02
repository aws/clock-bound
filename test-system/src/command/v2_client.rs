//! Tests for the published ClockBound 2.x client crate (`clock-bound-client` 2.x) against a real
//! daemon.
//!
//! Stops chronyd, then checks in order that:
//!
//! 1. `ClockBoundClient::new` fails before the daemon has ever run.
//! 2. `ClockBoundClient::new` succeeds once the daemon has started, within a startup grace period.
//! 3. Reads return [`ClockStatus::Synchronized`] within a startup grace period of the client being
//!    created. Reads continue to return [`ClockStatus::Synchronized`] while the daemon runs.
//! 4. After the daemon is stopped, reads keep succeeding and keep returning
//!    [`ClockStatus::Synchronized`] until they return [`ClockStatus::FreeRunning`]. That must
//!    happen within 5 seconds of the stop.
//! 5. Within a startup grace period of the daemon starting again, reads on that same client return
//!    [`ClockStatus::Synchronized`]. Reads continue to return it while the daemon runs.
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use clap::Parser;
use clock_bound_client::{ClockBoundClient, ClockBoundError, ClockBoundErrorKind, ClockStatus};
use tracing::info;

use crate::runtime::{
    ClockboundOptions, RuntimeArgs, clean_clockbound_environment, spawn_clockbound, stop_chronyd,
};

/// Time allowed after the daemon starts for the client to be intialized.
const STARTUP_GRACE_PERIOD: Duration = Duration::from_secs(2);
/// Upper bound on time for client to report `FreeRunning` after shutting down the daemon.
/// `FREE_RUNNING` may be encountered sooner since it is aligned with `as_of` + 5s.
const FREE_RUNNING_GRACE_PERIOD: Duration = Duration::from_secs(5);
/// Interval between sequential client reads.
/// Note: V2-client reads need to be much faster (at least during daemon restart)
/// in order to catch the initial shm0 reset and avoid stale cache reads.
const READ_INTERVAL: Duration = Duration::from_millis(25);
/// Number of client reads made during a repeated check.
const READ_COUNT: u32 = 20;

/// Arguments of the `v2-client` subcommand.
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
        Ok(_) => {
            bail!("ClockBoundClient::new succeeded before the daemon runs for the first time.")
        }
        Err(error) if error.kind == ClockBoundErrorKind::SegmentNotInitialized => {}
        Err(error) => bail!(
            "ClockBoundClient::new expected to fail with `SegmentNotInitialized`, but instead failed with: {error:?}"
        ),
    }

    let clockbound = spawn_clockbound(&chronyd, &options)?;
    let mut client = match wait_for_client(STARTUP_GRACE_PERIOD, READ_INTERVAL).await {
        Ok(client) => client,
        Err(error) if error.kind == ClockBoundErrorKind::SegmentNotInitialized => bail!(
            "no client could be created within {STARTUP_GRACE_PERIOD:?} of the daemon starting: {error:?}"
        ),
        Err(error) => bail!(
            "ClockBoundClient::new expected to fail only with `SegmentNotInitialized` while the daemon starts, but instead failed with: {error:?}"
        ),
    };

    // The daemon writes shm0 with `Unknown` status as soon as it starts, before it has any clock
    // parameters, so that clients never use data from a previous run. The client can be created
    // from that moment, but reads return `Unknown` until the daemon's first synchronization.
    wait_for_status(
        &mut client,
        &[ClockStatus::Unknown],
        ClockStatus::Synchronized,
        READ_INTERVAL,
        STARTUP_GRACE_PERIOD,
    )
    .await
    .context("the client did not become synchronized after it was created")?;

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
        &[ClockStatus::Synchronized],
        ClockStatus::FreeRunning,
        READ_INTERVAL,
        FREE_RUNNING_GRACE_PERIOD,
    )
    .await
    .context("the client did not report FreeRunning after the daemon stopped")?;

    let clockbound = spawn_clockbound(&chronyd, &options)?;
    // The client must read while the daemon restarts. The daemon wipes shm0 on every start, which
    // resets its generation number, and the 2.x reader returns its cached snapshot whenever the
    // generation equals the one it last read. A client that only reads after the daemon has
    // written as many times as before the stop would never see the new data.
    wait_for_status(
        &mut client,
        &[ClockStatus::FreeRunning, ClockStatus::Unknown],
        ClockStatus::Synchronized,
        READ_INTERVAL,
        STARTUP_GRACE_PERIOD,
    )
    .await
    .context("the existing client did not resynchronize after the daemon restarted")?;
    read_repeatedly(
        &mut client,
        READ_COUNT,
        READ_INTERVAL,
        ClockStatus::Synchronized,
    )
    .await
    .context("the existing client did not stay synchronized after the daemon restarted")?;

    clockbound.shutdown().await
}

/// Creates a client, retrying every `interval` while the segment is not initialized, until
/// `grace_period` has passed.
///
/// # Errors
///
/// Returns the last error from [`ClockBoundClient::new`]: a
/// [`ClockBoundErrorKind::SegmentNotInitialized`] once the grace period has passed, or any other
/// error immediately.
async fn wait_for_client(
    grace_period: Duration,
    interval: Duration,
) -> Result<ClockBoundClient, ClockBoundError> {
    let deadline = Instant::now() + grace_period;
    loop {
        match new_client() {
            Err(error)
                if error.kind == ClockBoundErrorKind::SegmentNotInitialized
                    && Instant::now() < deadline =>
            {
                tokio::time::sleep(interval).await;
            }
            result => return result,
        }
    }
}

/// Polls every `interval` until the client reports `target`. The reads must succeed, and report
/// one of `pending` until then.
///
/// A `pending` read is a failure once `grace_period` has passed since this was called. Any other
/// clock status is a failure right away.
async fn wait_for_status(
    client: &mut ClockBoundClient,
    pending: &[ClockStatus],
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
        let status = window.clock_status;
        if status == target {
            info!("client reported {target:?} after {elapsed:?}");
            return Ok(());
        }
        if !pending.contains(&status) {
            bail!(
                "the client reported {status:?} after {elapsed:?}, expected {target:?} or one of {pending:?}"
            );
        }
        if elapsed >= grace_period {
            bail!(
                "the client was still {status:?} after {elapsed:?}, expected {target:?} within {grace_period:?}"
            );
        }
        tokio::time::sleep(interval).await;
    }
}

/// Reads `count` times, `interval` apart, returning early on the first error, or on a clock
/// status other than `expected`.
async fn read_repeatedly(
    client: &mut ClockBoundClient,
    count: u32,
    interval: Duration,
    expected: ClockStatus,
) -> Result<()> {
    let start = Instant::now();
    for read in 1..=count {
        let window = client
            .now()
            .map_err(|error| anyhow!("read {read} of {count} failed: {error:?}"))?;
        if window.clock_status != expected {
            bail!(
                "read {read} of {count} reported {:?}, expected {expected:?}",
                window.clock_status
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

/// Creates a client with [`ClockBoundClient::new`], logging the outcome.
fn new_client() -> Result<ClockBoundClient, ClockBoundError> {
    let result = ClockBoundClient::new();
    match &result {
        Ok(_) => info!("client created"),
        Err(error) => info!("client creation failed: {}", error.detail),
    }
    result
}
