//! Demonstrates the [`runtime`](crate::runtime) module end to end.
//!
//! Stops chronyd, starts ClockBound, waits for it to come up, runs `cbctl status`, then stops
//! ClockBound and starts chronyd again. Requires root.
use std::path::PathBuf;
use std::process::ExitStatus;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::Parser;

use crate::runtime::{ClockboundOptions, RuntimeArgs, spawn_clockbound, stop_chronyd};

/// Time given to ClockBound to write its first state before `cbctl status` runs.
const STARTUP_WAIT: Duration = Duration::from_secs(2);

/// Arguments of the `runtime-demo` subcommand.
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
    #[clap(flatten)]
    runtime: RuntimeArgs,
}

/// Run the demonstration.
///
/// # Errors
///
/// Returns an error if chronyd cannot be stopped, ClockBound cannot be started or stopped, or
/// `cbctl status` fails. ClockBound is stopped and chronyd started again in every case.
pub fn run(args: &Args) -> Result<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("failed to build the Tokio runtime")?
        .block_on(run_demo(args))
}

async fn run_demo(args: &Args) -> Result<()> {
    // Declared first so it is dropped last: chronyd starts after ClockBound has stopped.
    let chronyd = stop_chronyd(args.runtime.restore_policy())?;

    let mut options = ClockboundOptions::new(&args.clockbound);
    options.verbose = args.verbose;
    options.configuration.clone_from(&args.configuration);
    options
        .log_file
        .clone_from(&args.runtime.clockbound_log_file);
    let clockbound = spawn_clockbound(&chronyd, &options)?;

    tokio::time::sleep(STARTUP_WAIT).await;
    let status = run_cbctl_status(&args.cbctl).await;

    // Always stop the daemon, even when cbctl failed.
    let shutdown = clockbound.shutdown().await;
    status?;
    shutdown
}

/// Runs `cbctl status` with its output going to this process's stdout and stderr.
async fn run_cbctl_status(cbctl: &PathBuf) -> Result<()> {
    let status: ExitStatus = tokio::process::Command::new(cbctl)
        .arg("status")
        .status()
        .await
        .with_context(|| format!("failed to run {} status", cbctl.display()))?;
    if !status.success() {
        bail!("{} status exited with {status}", cbctl.display());
    }
    Ok(())
}
