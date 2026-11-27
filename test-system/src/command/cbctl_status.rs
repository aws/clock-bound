//! Tests for the `cbctl status` command against a real daemon.
//!
//! Stops chronyd, then checks in order that:
//!
//! 1. `cbctl status` exits 1 and reports that the segment was not found, before the daemon has
//!    ever run.
//! 2. `cbctl status` exits 0 once the daemon has started, within a startup grace period.
//! 3. Its output has the layout of a valid clock status: every line in order, labels aligned, and
//!    each value in its rendered format.
mod expected;

use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::Parser;
use tracing::info;

use crate::runtime::{
    ClockboundOptions, RuntimeArgs, clean_clockbound_environment, spawn_clockbound, stop_chronyd,
};

/// Time allowed after the daemon starts for `cbctl status` to succeed.
const STARTUP_GRACE_PERIOD: Duration = Duration::from_secs(2);
/// Interval between `cbctl status` runs while waiting for the daemon.
const POLL_INTERVAL: Duration = Duration::from_secs(1);

/// Arguments of the `cbctl-status` subcommand.
#[derive(Debug, Parser)]
pub struct Args {
    /// Path to the `clockbound` binary.
    #[clap(long)]
    clockbound: PathBuf,
    /// Path to the `cbctl` binary.
    #[clap(long)]
    cbctl: PathBuf,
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
/// Returns an error if a check fails, or if chronyd, ClockBound or `cbctl` cannot be controlled.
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

    let output = cbctl_status(&args.cbctl).await?;
    if !expected::is_not_found(&output) {
        bail!(
            "cbctl status expected to report the segment was not found before the daemon runs for the first time, but {}",
            describe(&output)
        );
    }

    let clockbound = spawn_clockbound(&chronyd, &options)?;
    let output = wait_for_status(&args.cbctl, STARTUP_GRACE_PERIOD, POLL_INTERVAL).await?;
    if !output.status.success() || !output.stderr.is_empty() {
        bail!(
            "cbctl status did not succeed within {STARTUP_GRACE_PERIOD:?} of the daemon starting: {}",
            describe(&output)
        );
    }
    let stdout =
        String::from_utf8(output.stdout).context("cbctl status printed non UTF-8 output")?;
    if !expected::is_valid_status_output(&stdout) {
        bail!("cbctl status output does not have the layout of any clock status:\n{stdout}");
    }
    info!("cbctl status reported:\n{stdout}");

    clockbound.shutdown().await
}

/// Runs `cbctl status` every `interval` while it reports that the segment is not found or
/// incomplete, until `grace_period` has passed.
///
/// Returns the output of the last run: a success, any other failure, or a not found or
/// incomplete failure once the grace period has passed.
async fn wait_for_status(
    cbctl: &Path,
    grace_period: Duration,
    interval: Duration,
) -> Result<Output> {
    let deadline = Instant::now() + grace_period;
    loop {
        let output = cbctl_status(cbctl).await?;
        if !output.status.success() {
            info!(
                "cbctl status exited with {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
        }
        if !expected::is_startup_error(&output) || Instant::now() >= deadline {
            return Ok(output);
        }
        tokio::time::sleep(interval).await;
    }
}

/// Runs `cbctl status` and captures its output.
async fn cbctl_status(cbctl: &Path) -> Result<Output> {
    tokio::process::Command::new(cbctl)
        .arg("status")
        .output()
        .await
        .with_context(|| format!("failed to run {} status", cbctl.display()))
}

/// Describes the exit status and output of a `cbctl status` run.
fn describe(output: &Output) -> String {
    format!(
        "'cbctl status' exited with {}, stdout {:?} and stderr {:?}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}
