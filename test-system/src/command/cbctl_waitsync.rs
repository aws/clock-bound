//! Tests for the `cbctl waitsync` command.
//!
//! Validates that `cbctl waitsync` returns the expected error codes for each scenario.
//! 0: the clock is ready.
//! 1: the clock did not become ready within the timeout.
//! 2: waiting can never succeed, for example on a virtualized EC2 instance where the VMClock device is expected but missing.
//!
//! cbctl waitsync [--system-clock] [--timeout-seconds SECONDS] [--verbose]
mod expected;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use clap::Parser;

use expected::CbctlWaitsyncOutput;

use crate::runtime::{
    ClockboundOptions, RuntimeArgs, clean_clockbound_environment, spawn_clockbound, stop_chronyd,
};

const TIMEOUT_INVALID_STR: &str = "abc";
const TIMEOUT_SECS: u64 = 3;
const TIMEOUT_SECS_LONG: u64 = 120;

/// Modes for running waitsync - default (without `--system-clock`) and with `--system-clock`.
const WAITSYNC_MODES: [&[&str]; 2] = [&[], &["--system-clock"]];

/// Command-line arguments for the `cbctl-waitsync` test.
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

/// Run the `cbctl-waitsync` test.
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
    let chronyd = stop_chronyd(args.runtime.restore_policy())?;

    let mut options = ClockboundOptions::new(&args.clockbound);
    options.verbose = args.verbose;
    options.configuration.clone_from(&args.configuration);
    options
        .log_file
        .clone_from(&args.runtime.clockbound_log_file);

    // invalid input test
    let waitsync_args = ["-t", TIMEOUT_INVALID_STR];
    let output = run_cbctl_waitsync(&args.cbctl, &waitsync_args).await?;
    output.check(output.is_fatal(), &waitsync_args, "expected to fail")?;
    output.check(
        output.has_invalid_timeout_message(TIMEOUT_INVALID_STR),
        &waitsync_args,
        "expected an invalid value error on stderr",
    )?;

    let timeout = TIMEOUT_SECS.to_string();
    let timeout_long = TIMEOUT_SECS_LONG.to_string();

    // run tests with and without `--system-clock`
    for mode in WAITSYNC_MODES {
        // start each mode from a clean state, so no shared memory segment is left from the
        // previous mode's daemon.
        clean_clockbound_environment(&args.log_directory)?;

        // test before starting daemon
        let mut waitsync_args = mode.to_vec();
        waitsync_args.extend(["-t", timeout.as_str()]);
        let output = run_cbctl_waitsync(&args.cbctl, &waitsync_args).await?;
        output.check(
            output.is_timeout(),
            &waitsync_args,
            "with daemon not running expected to timeout",
        )?;
        output.check(
            output.has_timeout_message(TIMEOUT_SECS),
            &waitsync_args,
            "with daemon not running expected a timeout message on stderr",
        )?;

        // tests with daemon running
        let clockbound = spawn_clockbound(&chronyd, &options)?;
        let mut waitsync_args = mode.to_vec();
        waitsync_args.extend(["-t", timeout_long.as_str()]);
        let output = run_cbctl_waitsync(&args.cbctl, &waitsync_args).await?;
        output.check(
            output.is_synchronized(),
            &waitsync_args,
            "with daemon running expected to succeed",
        )?;

        // tests after daemon shutdown
        clockbound.shutdown().await?;
        ensure!(
            Path::new("/var/run/clockbound/shm1").exists(),
            "expected shm1 to remain after shutdown"
        );
        let mut waitsync_args = mode.to_vec();
        waitsync_args.extend(["-t", timeout.as_str()]);
        let output = run_cbctl_waitsync(&args.cbctl, &waitsync_args).await?;
        output.check(
            output.is_timeout(),
            &waitsync_args,
            "immediately after daemon shutdown expected to timeout",
        )?;
        output.check(
            output.has_timeout_message(TIMEOUT_SECS),
            &waitsync_args,
            "immediately after daemon shutdown expected a timeout message on stderr",
        )?;
    }

    Ok(())
}

/// Runs `cbctl waitsync` with `waitsync_args` and captures its output.
async fn run_cbctl_waitsync(
    cbctl: &PathBuf,
    waitsync_args: &[&str],
) -> Result<CbctlWaitsyncOutput> {
    tokio::process::Command::new(cbctl)
        .arg("waitsync")
        .args(waitsync_args)
        .output()
        .await
        .map(CbctlWaitsyncOutput::from)
        .with_context(|| {
            format!(
                "failed to run {} waitsync {}",
                cbctl.display(),
                waitsync_args.join(" ")
            )
        })
}
