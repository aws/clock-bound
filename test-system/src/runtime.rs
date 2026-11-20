//! Runtime environment for tests that run against a real ClockBound daemon.
//!
//! The daemon must be the only time daemon on the host. This module provides:
//!
//! - [`stop_chronyd`]: stops chronyd and returns a [`ChronydGuard`] that starts it again on drop.
//! - [`spawn_clockbound`]: starts the daemon and returns a [`ClockboundProcess`] that stops it with
//!   SIGINT on [`ClockboundProcess::shutdown`] or drop.
//! - [`clean_clockbound_environment`]: removes shared memory segments and logs left by earlier runs.
//!
//! Callers must run with enough privilege to control systemd units, signal the daemon, and delete
//! its files. Insufficient privilege surfaces as an error from the failing command.
//!
//! Drop only runs on unwind. Build the test binary with the `test-release` profile, not `release`
//! (which aborts on panic).

use std::fs::{self, OpenOptions};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::Args;
use mockall_double::double;
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use tracing::{info, warn};

use self::systemctl::UnitState;

#[double]
use self::systemctl::Systemctl;

mod systemctl;

/// Where the daemon writes its shared memory segments.
const SHM_DIR: &str = "/var/run/clockbound";
/// Shared memory segment file names inside [`SHM_DIR`].
const SHM_FILES: [&str; 2] = ["shm0", "shm1"];
/// File that receives the daemon's stdout and stderr unless overridden.
pub const DEFAULT_CLOCKBOUND_LOG_FILE: &str = "clockbound.log";
/// Time allowed for the daemon to exit after SIGINT.
const DEFAULT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);
/// Time allowed for chronyd to be confirmed stopped.
const DEFAULT_SETTLE_TIMEOUT: Duration = Duration::from_secs(30);
/// Interval between checks while waiting for chronyd to stop.
const CHRONYD_POLL_INTERVAL: Duration = Duration::from_millis(250);
/// Interval between checks while waiting on a process.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const CHRONYD_UNIT: &str = "chronyd";
const PROC_DIR: &str = "/proc";

/// Command line options shared by tests that use this module.
#[derive(Debug, Clone, Args, PartialEq, Eq)]
pub struct RuntimeArgs {
    /// Record whether chronyd was running before the test and restore only that state afterwards.
    /// Without this flag chronyd is always started afterwards.
    #[clap(long)]
    pub restore_prior_chronyd_state: bool,
    /// File that receives the stdout and stderr of the ClockBound daemon.
    #[clap(long, default_value = DEFAULT_CLOCKBOUND_LOG_FILE)]
    pub clockbound_log_file: PathBuf,
}

impl RuntimeArgs {
    /// The chronyd restore behavior selected on the command line.
    pub fn restore_policy(&self) -> RestorePolicy {
        if self.restore_prior_chronyd_state {
            RestorePolicy::PriorState
        } else {
            RestorePolicy::AlwaysStart
        }
    }
}

/// What [`ChronydGuard`] does to chronyd when dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestorePolicy {
    /// Always start chronyd.
    AlwaysStart,
    /// Start chronyd only if it was active before [`stop_chronyd`] ran.
    PriorState,
}

/// Proof that chronyd is not running. Starts chronyd again on drop, on a best effort basis.
#[derive(Debug)]
pub struct ChronydGuard {
    systemctl: Systemctl,
    start_on_drop: bool,
}

/// Stops chronyd and confirms that it is not running.
///
/// The returned guard starts chronyd again when dropped. Failure to start it is logged, not
/// propagated.
///
/// # Errors
///
/// Returns an error if `systemctl` fails, or if chronyd is still active, or a `chronyd` process
/// still exists, after the settle timeout. When chronyd was possibly stopped, it is started again
/// before the error is returned.
// In test builds `Systemctl` is the mock, which is not a unit struct.
#[allow(clippy::default_constructed_unit_structs)]
pub fn stop_chronyd(policy: RestorePolicy) -> Result<ChronydGuard> {
    stop_chronyd_with(
        Systemctl::default(),
        Path::new(PROC_DIR),
        DEFAULT_SETTLE_TIMEOUT,
        policy,
    )
}

fn stop_chronyd_with(
    systemctl: Systemctl,
    proc_dir: &Path,
    settle_timeout: Duration,
    policy: RestorePolicy,
) -> Result<ChronydGuard> {
    let was_active = systemctl.active_state(CHRONYD_UNIT)? == UnitState::Active;
    // Built before stopping so that any failure below also starts chronyd again.
    let guard = ChronydGuard {
        systemctl,
        start_on_drop: policy == RestorePolicy::AlwaysStart || was_active,
    };
    guard
        .systemctl
        .stop(CHRONYD_UNIT)
        .context("failed to stop chronyd")?;
    guard.confirm_stopped(proc_dir, settle_timeout)?;
    info!(was_active, "chronyd stopped");
    Ok(guard)
}

impl Drop for ChronydGuard {
    fn drop(&mut self) {
        if !self.start_on_drop {
            info!("chronyd was not active before the test, leaving it stopped");
            return;
        }
        match self.systemctl.start(CHRONYD_UNIT) {
            Ok(()) => info!("chronyd started"),
            Err(error) => warn!(?error, "failed to start chronyd again"),
        }
    }
}

impl ChronydGuard {
    /// Waits until the unit is stopped and no process named `chronyd` exists. On failure the error
    /// lists every distinct unit state seen, in order.
    fn confirm_stopped(&self, proc_dir: &Path, settle_timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + settle_timeout;
        let mut states_seen: Vec<UnitState> = Vec::new();
        loop {
            let state = self.systemctl.active_state(CHRONYD_UNIT)?;
            let process_running =
                chronyd_process_exists(proc_dir).context("failed to look for a chronyd process")?;
            if state.is_stopped() && !process_running {
                return Ok(());
            }
            if states_seen.last() != Some(&state) {
                info!(?state, process_running, "chronyd not yet stopped");
                states_seen.push(state);
            }
            if Instant::now() >= deadline {
                bail!(
                    "chronyd is not confirmed stopped after {settle_timeout:?}: \
                     unit states seen {states_seen:?}, chronyd process running: {process_running}"
                );
            }
            std::thread::sleep(CHRONYD_POLL_INTERVAL);
        }
    }
}

fn chronyd_process_exists(proc_dir: &Path) -> Result<bool> {
    let entries =
        fs::read_dir(proc_dir).with_context(|| format!("failed to read {}", proc_dir.display()))?;
    for entry in entries {
        let entry = entry.with_context(|| format!("failed to read {}", proc_dir.display()))?;
        // A process can exit between listing and reading, and non-process entries have no comm.
        let Ok(comm) = fs::read_to_string(entry.path().join("comm")) else {
            continue;
        };
        if comm.trim() == CHRONYD_UNIT {
            return Ok(true);
        }
    }
    Ok(false)
}

/// How to start the ClockBound daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClockboundOptions {
    /// Path to the `clockbound` binary.
    pub binary: PathBuf,
    /// Pass `--verbose`.
    pub verbose: bool,
    /// Pass `--configuration <path>`.
    pub configuration: Option<PathBuf>,
    /// File that receives stdout and stderr. Created if missing, appended to otherwise.
    pub log_file: PathBuf,
    /// Time allowed for the daemon to exit after SIGINT.
    pub shutdown_timeout: Duration,
}

impl ClockboundOptions {
    /// Options for `binary` with defaults: not verbose, no configuration file, logging to
    /// [`DEFAULT_CLOCKBOUND_LOG_FILE`].
    pub fn new(binary: impl Into<PathBuf>) -> Self {
        Self {
            binary: binary.into(),
            verbose: false,
            configuration: None,
            log_file: PathBuf::from(DEFAULT_CLOCKBOUND_LOG_FILE),
            shutdown_timeout: DEFAULT_SHUTDOWN_TIMEOUT,
        }
    }

    fn command(&self) -> tokio::process::Command {
        let mut command = tokio::process::Command::new(&self.binary);
        if self.verbose {
            command.arg("--verbose");
        }
        if let Some(configuration) = &self.configuration {
            command.arg("--configuration").arg(configuration);
        }
        command
    }
}

/// Starts the ClockBound daemon.
///
/// `_chronyd` is not used. Requiring it makes the type system guarantee that chronyd was stopped
/// first, and borrows it so it cannot be dropped (restarting chronyd) while this call runs.
///
/// Must be called from within a Tokio runtime.
///
/// # Errors
///
/// Returns an error if the log file cannot be opened or the binary cannot be spawned.
pub fn spawn_clockbound(
    _chronyd: &ChronydGuard,
    options: &ClockboundOptions,
) -> Result<ClockboundProcess> {
    ClockboundProcess::spawn(
        options.command(),
        &options.log_file,
        options.shutdown_timeout,
    )
}

/// A running ClockBound daemon. Stopped with SIGINT on [`shutdown`](Self::shutdown) or drop.
#[derive(Debug)]
pub struct ClockboundProcess {
    /// `None` once shut down.
    child: Option<tokio::process::Child>,
    shutdown_timeout: Duration,
}

impl ClockboundProcess {
    /// Runs `command` with stdout and stderr appended to `log_file`.
    fn spawn(
        mut command: tokio::process::Command,
        log_file: &Path,
        shutdown_timeout: Duration,
    ) -> Result<Self> {
        let stdout = OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_file)
            .with_context(|| format!("failed to open log file {}", log_file.display()))?;
        let stderr = stdout
            .try_clone()
            .context("failed to duplicate the log file handle")?;
        let child = command
            .stdin(Stdio::null())
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr))
            .kill_on_drop(true)
            .spawn()
            .with_context(|| {
                format!(
                    "failed to spawn {}",
                    command.as_std().get_program().to_string_lossy()
                )
            })?;
        info!(pid = ?child.id(), program = ?command.as_std().get_program(), ?log_file, "clockbound started");
        Ok(Self {
            child: Some(child),
            shutdown_timeout,
        })
    }

    /// Sends SIGINT and waits for the daemon to exit.
    ///
    /// If the daemon does not exit within the shutdown timeout it is killed and an error is
    /// returned.
    ///
    /// # Errors
    ///
    /// Returns an error if SIGINT cannot be sent, the daemon outlives the timeout, or it exits
    /// unsuccessfully.
    pub async fn shutdown(mut self) -> Result<()> {
        let Some(mut child) = self.child.take() else {
            return Ok(());
        };
        if let Err(error) = send_sigint(&child) {
            // Do not leave the daemon running.
            let _ = child.kill().await;
            return Err(error);
        }
        match tokio::time::timeout(self.shutdown_timeout, child.wait()).await {
            Ok(Ok(status)) if status.success() => {
                info!("clockbound stopped");
                Ok(())
            }
            Ok(Ok(status)) => bail!("clockbound exited unsuccessfully after SIGINT: {status}"),
            Ok(Err(error)) => Err(error).context("failed to wait for clockbound"),
            Err(_) => {
                let _ = child.kill().await;
                bail!(
                    "clockbound did not exit within {:?} of SIGINT, it was killed",
                    self.shutdown_timeout
                )
            }
        }
    }
}

impl Drop for ClockboundProcess {
    /// Blocking fallback for when [`shutdown`](Self::shutdown) was not called, such as on panic.
    fn drop(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        if let Err(error) = send_sigint(&child) {
            warn!(?error, "failed to send SIGINT to clockbound, killing it");
        } else if wait_blocking(&mut child, self.shutdown_timeout) {
            return;
        } else {
            warn!(timeout = ?self.shutdown_timeout, "clockbound ignored SIGINT, killing it");
        }
        if let Err(error) = child.start_kill() {
            warn!(?error, "failed to kill clockbound");
            return;
        }
        if !wait_blocking(&mut child, DEFAULT_SHUTDOWN_TIMEOUT) {
            warn!("clockbound still running after kill");
        }
    }
}

fn send_sigint(child: &tokio::process::Child) -> Result<()> {
    // No id means the child was already reaped.
    let Some(id) = child.id() else {
        return Ok(());
    };
    let pid = i32::try_from(id).with_context(|| format!("pid {id} does not fit in i32"))?;
    kill(Pid::from_raw(pid), Signal::SIGINT)
        .with_context(|| format!("failed to send SIGINT to {pid}"))
}

/// Polls until the child has exited. Returns false if it is still running at the timeout.
fn wait_blocking(child: &mut tokio::process::Child, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) => {}
            Err(error) => {
                warn!(?error, "failed to poll clockbound");
                return false;
            }
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// Removes files a previous ClockBound run may have left: the `shm0` and `shm1` segments and the
/// log directory `log_dir` with everything in it. Missing paths are not an error.
///
/// Call this before starting the daemon.
///
/// # Errors
///
/// Returns an error if `log_dir` is not an absolute path with at least one normal component
/// (refusing `/` and relative paths), or if a path exists but cannot be removed.
pub fn clean_clockbound_environment(log_dir: &Path) -> Result<()> {
    clean_environment(Path::new(SHM_DIR), log_dir)
}

fn clean_environment(shm_dir: &Path, log_dir: &Path) -> Result<()> {
    let has_normal_component = log_dir
        .components()
        .any(|component| matches!(component, Component::Normal(_)));
    if !log_dir.is_absolute() || !has_normal_component {
        bail!(
            "refusing to remove log directory {}: it must be an absolute path other than /",
            log_dir.display()
        );
    }
    for name in SHM_FILES {
        let path = shm_dir.join(name);
        remove_if_exists(&path, fs::remove_file(&path))?;
    }
    remove_if_exists(log_dir, fs::remove_dir_all(log_dir))
}

fn remove_if_exists(path: &Path, result: std::io::Result<()>) -> Result<()> {
    match result {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(error).with_context(|| format!("failed to remove {}", path.display()))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use mockall::{Sequence, predicate::eq};
    use tempfile::TempDir;

    use super::*;

    fn expect_state(systemctl: &mut Systemctl, sequence: &mut Sequence, state: UnitState) {
        systemctl
            .expect_active_state()
            .with(eq(CHRONYD_UNIT))
            .times(1)
            .in_sequence(sequence)
            .return_once(|_| Ok(state));
    }

    fn expect_stop(systemctl: &mut Systemctl, sequence: &mut Sequence) {
        systemctl
            .expect_stop()
            .with(eq(CHRONYD_UNIT))
            .times(1)
            .in_sequence(sequence)
            .returning(|_| Ok(()));
    }

    fn expect_start(systemctl: &mut Systemctl, sequence: &mut Sequence) {
        systemctl
            .expect_start()
            .with(eq(CHRONYD_UNIT))
            .times(1)
            .in_sequence(sequence)
            .returning(|_| Ok(()));
    }

    /// An empty stand-in for `/proc`.
    fn proc_dir() -> TempDir {
        TempDir::new().unwrap()
    }

    fn add_process(proc_dir: &TempDir, pid: &str, comm: &str) {
        let process = proc_dir.path().join(pid);
        fs::create_dir(&process).unwrap();
        fs::write(process.join("comm"), format!("{comm}\n")).unwrap();
    }

    fn stop(
        systemctl: Systemctl,
        proc_dir: &TempDir,
        policy: RestorePolicy,
    ) -> Result<ChronydGuard> {
        stop_chronyd_with(systemctl, proc_dir.path(), Duration::ZERO, policy)
    }

    /// A guard for tests that need proof of a stopped chronyd. Does nothing on drop.
    fn idle_guard() -> ChronydGuard {
        ChronydGuard {
            systemctl: Systemctl::default(),
            start_on_drop: false,
        }
    }

    #[test]
    fn stop_chronyd_stops_confirms_and_drop_starts_it_again() {
        let mut systemctl = Systemctl::default();
        let mut sequence = Sequence::new();
        expect_state(&mut systemctl, &mut sequence, UnitState::Active);
        expect_stop(&mut systemctl, &mut sequence);
        expect_state(&mut systemctl, &mut sequence, UnitState::Inactive);
        expect_start(&mut systemctl, &mut sequence);

        let guard = stop(systemctl, &proc_dir(), RestorePolicy::AlwaysStart).unwrap();
        drop(guard);
    }

    #[test]
    fn a_failed_unit_counts_as_stopped() {
        let mut systemctl = Systemctl::default();
        let mut sequence = Sequence::new();
        expect_state(&mut systemctl, &mut sequence, UnitState::Active);
        expect_stop(&mut systemctl, &mut sequence);
        expect_state(&mut systemctl, &mut sequence, UnitState::Failed);
        expect_start(&mut systemctl, &mut sequence);

        assert!(stop(systemctl, &proc_dir(), RestorePolicy::AlwaysStart).is_ok());
    }

    #[test]
    fn always_start_starts_chronyd_that_was_already_stopped() {
        let mut systemctl = Systemctl::default();
        let mut sequence = Sequence::new();
        expect_state(&mut systemctl, &mut sequence, UnitState::Inactive);
        expect_stop(&mut systemctl, &mut sequence);
        expect_state(&mut systemctl, &mut sequence, UnitState::Inactive);
        expect_start(&mut systemctl, &mut sequence);

        assert!(stop(systemctl, &proc_dir(), RestorePolicy::AlwaysStart).is_ok());
    }

    #[test]
    fn prior_state_leaves_chronyd_stopped_if_it_was_stopped() {
        let mut systemctl = Systemctl::default();
        let mut sequence = Sequence::new();
        expect_state(&mut systemctl, &mut sequence, UnitState::Inactive);
        expect_stop(&mut systemctl, &mut sequence);
        expect_state(&mut systemctl, &mut sequence, UnitState::Inactive);
        systemctl.expect_start().never();

        assert!(stop(systemctl, &proc_dir(), RestorePolicy::PriorState).is_ok());
    }

    #[test]
    fn prior_state_starts_chronyd_if_it_was_active() {
        let mut systemctl = Systemctl::default();
        let mut sequence = Sequence::new();
        expect_state(&mut systemctl, &mut sequence, UnitState::Active);
        expect_stop(&mut systemctl, &mut sequence);
        expect_state(&mut systemctl, &mut sequence, UnitState::Inactive);
        expect_start(&mut systemctl, &mut sequence);

        assert!(stop(systemctl, &proc_dir(), RestorePolicy::PriorState).is_ok());
    }

    #[test]
    fn stop_chronyd_fails_if_the_unit_stays_active_and_starts_it_again() {
        let mut systemctl = Systemctl::default();
        let mut sequence = Sequence::new();
        expect_state(&mut systemctl, &mut sequence, UnitState::Active);
        expect_stop(&mut systemctl, &mut sequence);
        expect_state(&mut systemctl, &mut sequence, UnitState::Active);
        expect_start(&mut systemctl, &mut sequence);

        let error = stop(systemctl, &proc_dir(), RestorePolicy::AlwaysStart).unwrap_err();

        assert!(
            error.to_string().contains("not confirmed stopped"),
            "{error:#}"
        );
    }

    #[test]
    fn stop_chronyd_fails_if_the_unit_is_still_changing_state() {
        let mut systemctl = Systemctl::default();
        let mut sequence = Sequence::new();
        expect_state(&mut systemctl, &mut sequence, UnitState::Active);
        expect_stop(&mut systemctl, &mut sequence);
        expect_state(
            &mut systemctl,
            &mut sequence,
            UnitState::Other("deactivating".to_owned()),
        );
        expect_start(&mut systemctl, &mut sequence);

        assert!(stop(systemctl, &proc_dir(), RestorePolicy::AlwaysStart).is_err());
    }

    #[test]
    fn stop_chronyd_fails_if_a_chronyd_process_remains() {
        let mut systemctl = Systemctl::default();
        let mut sequence = Sequence::new();
        expect_state(&mut systemctl, &mut sequence, UnitState::Active);
        expect_stop(&mut systemctl, &mut sequence);
        expect_state(&mut systemctl, &mut sequence, UnitState::Inactive);
        expect_start(&mut systemctl, &mut sequence);
        let proc_dir = proc_dir();
        add_process(&proc_dir, "4242", "chronyd");

        let error = stop(systemctl, &proc_dir, RestorePolicy::AlwaysStart).unwrap_err();

        assert!(
            error.to_string().contains("process running: true"),
            "{error:#}"
        );
    }

    #[test]
    fn stop_chronyd_ignores_unrelated_processes_and_non_process_entries() {
        let mut systemctl = Systemctl::default();
        let mut sequence = Sequence::new();
        expect_state(&mut systemctl, &mut sequence, UnitState::Active);
        expect_stop(&mut systemctl, &mut sequence);
        expect_state(&mut systemctl, &mut sequence, UnitState::Inactive);
        expect_start(&mut systemctl, &mut sequence);
        let proc_dir = proc_dir();
        add_process(&proc_dir, "4242", "bash");
        fs::write(proc_dir.path().join("uptime"), "1 1\n").unwrap();

        assert!(stop(systemctl, &proc_dir, RestorePolicy::AlwaysStart).is_ok());
    }

    #[test]
    fn stop_chronyd_fails_if_stop_fails_and_starts_it_again() {
        let mut systemctl = Systemctl::default();
        let mut sequence = Sequence::new();
        expect_state(&mut systemctl, &mut sequence, UnitState::Active);
        systemctl
            .expect_stop()
            .times(1)
            .in_sequence(&mut sequence)
            .returning(|_| Err(anyhow::anyhow!("Access denied")));
        expect_start(&mut systemctl, &mut sequence);

        let error = stop(systemctl, &proc_dir(), RestorePolicy::AlwaysStart).unwrap_err();

        assert!(format!("{error:#}").contains("Access denied"), "{error:#}");
    }

    #[test]
    fn stop_chronyd_fails_if_the_state_cannot_be_read() {
        let mut systemctl = Systemctl::default();
        systemctl
            .expect_active_state()
            .times(1)
            .returning(|_| Err(anyhow::anyhow!("no systemctl")));
        systemctl.expect_stop().never();
        systemctl.expect_start().never();

        assert!(stop(systemctl, &proc_dir(), RestorePolicy::AlwaysStart).is_err());
    }

    #[test]
    fn failing_to_start_chronyd_again_does_not_panic() {
        let mut systemctl = Systemctl::default();
        let mut sequence = Sequence::new();
        expect_state(&mut systemctl, &mut sequence, UnitState::Active);
        expect_stop(&mut systemctl, &mut sequence);
        expect_state(&mut systemctl, &mut sequence, UnitState::Inactive);
        systemctl
            .expect_start()
            .times(1)
            .in_sequence(&mut sequence)
            .returning(|_| Err(anyhow::anyhow!("Access denied")));

        let guard = stop(systemctl, &proc_dir(), RestorePolicy::AlwaysStart).unwrap();
        drop(guard);
    }

    #[test]
    fn restore_policy_follows_the_flag() {
        let args = |flag| RuntimeArgs {
            restore_prior_chronyd_state: flag,
            clockbound_log_file: PathBuf::from(DEFAULT_CLOCKBOUND_LOG_FILE),
        };
        assert_eq!(args(false).restore_policy(), RestorePolicy::AlwaysStart);
        assert_eq!(args(true).restore_policy(), RestorePolicy::PriorState);
    }

    #[test]
    fn command_includes_verbose_and_configuration_only_when_set() {
        let arguments = |options: &ClockboundOptions| {
            options
                .command()
                .as_std()
                .get_args()
                .map(|argument| argument.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        let mut options = ClockboundOptions::new("/bin/clockbound");
        assert!(arguments(&options).is_empty());

        options.verbose = true;
        options.configuration = Some(PathBuf::from("/etc/cb.toml"));
        assert_eq!(
            arguments(&options),
            ["--verbose", "--configuration", "/etc/cb.toml"]
        );
    }

    #[test]
    fn new_options_log_to_the_default_file() {
        let options = ClockboundOptions::new("/bin/clockbound");
        assert_eq!(options.log_file, PathBuf::from("clockbound.log"));
    }

    /// A shell that prints `ready` once its SIGINT handler is installed, then idles.
    /// `on_sigint` is the trap action: `exit 0` to stop gracefully, or empty to ignore SIGINT.
    fn shell_daemon(on_sigint: &str) -> tokio::process::Command {
        let mut command = tokio::process::Command::new("sh");
        command.args([
            "-c",
            &format!(
                "trap '{on_sigint}' INT; echo ready; echo oops >&2; while true; do sleep 0.05; done"
            ),
        ]);
        command
    }

    async fn wait_until_ready(log_file: &Path) {
        for _ in 0..200 {
            let log = fs::read_to_string(log_file).unwrap_or_default();
            if log.contains("ready") {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("daemon never became ready");
    }

    const TIMEOUT: Duration = Duration::from_secs(10);

    #[tokio::test]
    async fn shutdown_stops_the_daemon_and_both_streams_are_logged() {
        let dir = TempDir::new().unwrap();
        let log_file = dir.path().join("out.log");
        let process = ClockboundProcess::spawn(shell_daemon("exit 0"), &log_file, TIMEOUT).unwrap();
        wait_until_ready(&log_file).await;

        process.shutdown().await.unwrap();

        let log = fs::read_to_string(&log_file).unwrap();
        assert!(log.contains("ready") && log.contains("oops"), "{log}");
    }

    #[tokio::test]
    async fn spawn_appends_to_an_existing_log_file() {
        let dir = TempDir::new().unwrap();
        let log_file = dir.path().join("out.log");
        fs::write(&log_file, "earlier\n").unwrap();
        let process = ClockboundProcess::spawn(shell_daemon("exit 0"), &log_file, TIMEOUT).unwrap();
        wait_until_ready(&log_file).await;

        process.shutdown().await.unwrap();

        assert!(
            fs::read_to_string(&log_file)
                .unwrap()
                .starts_with("earlier\n")
        );
    }

    #[tokio::test]
    async fn shutdown_kills_a_daemon_that_ignores_sigint_and_reports_it() {
        let dir = TempDir::new().unwrap();
        let log_file = dir.path().join("out.log");
        let process =
            ClockboundProcess::spawn(shell_daemon(""), &log_file, Duration::from_millis(300))
                .unwrap();
        wait_until_ready(&log_file).await;

        let error = process.shutdown().await.unwrap_err();

        assert!(error.to_string().contains("did not exit"), "{error:#}");
    }

    #[tokio::test]
    async fn shutdown_reports_a_daemon_that_exits_unsuccessfully() {
        let dir = TempDir::new().unwrap();
        let log_file = dir.path().join("out.log");
        let process = ClockboundProcess::spawn(shell_daemon("exit 3"), &log_file, TIMEOUT).unwrap();
        wait_until_ready(&log_file).await;

        let error = process.shutdown().await.unwrap_err();

        assert!(error.to_string().contains("unsuccessfully"), "{error:#}");
    }

    #[tokio::test]
    async fn drop_stops_the_daemon_with_sigint() {
        let dir = TempDir::new().unwrap();
        let log_file = dir.path().join("out.log");
        let process = ClockboundProcess::spawn(shell_daemon("exit 0"), &log_file, TIMEOUT).unwrap();
        wait_until_ready(&log_file).await;
        let id = process.child.as_ref().unwrap().id().unwrap();
        let pid = Pid::from_raw(i32::try_from(id).unwrap());

        drop(process);

        // Signal 0 only checks existence. The child was reaped by drop, so the pid is gone.
        assert!(kill(pid, None).is_err());
    }

    #[tokio::test]
    async fn drop_kills_a_daemon_that_ignores_sigint() {
        let dir = TempDir::new().unwrap();
        let log_file = dir.path().join("out.log");
        let process =
            ClockboundProcess::spawn(shell_daemon(""), &log_file, Duration::from_millis(300))
                .unwrap();
        wait_until_ready(&log_file).await;
        let id = process.child.as_ref().unwrap().id().unwrap();
        let pid = Pid::from_raw(i32::try_from(id).unwrap());

        drop(process);

        assert!(kill(pid, None).is_err());
    }

    #[tokio::test]
    async fn spawn_clockbound_fails_for_a_missing_binary() {
        let dir = TempDir::new().unwrap();
        let mut options = ClockboundOptions::new(dir.path().join("missing"));
        options.log_file = dir.path().join("out.log");

        assert!(spawn_clockbound(&idle_guard(), &options).is_err());
    }

    #[tokio::test]
    async fn spawn_clockbound_fails_if_the_log_file_cannot_be_opened() {
        let dir = TempDir::new().unwrap();
        let mut options = ClockboundOptions::new("/bin/sh");
        options.log_file = dir.path().join("no-such-dir/out.log");

        assert!(spawn_clockbound(&idle_guard(), &options).is_err());
    }

    #[test]
    fn clean_removes_shm_files_and_the_log_directory() {
        let dir = TempDir::new().unwrap();
        let shm_dir = dir.path().join("shm");
        let log_dir = dir.path().join("logs");
        fs::create_dir_all(log_dir.join("nested")).unwrap();
        fs::write(log_dir.join("nested/a.log"), "x").unwrap();
        fs::create_dir(&shm_dir).unwrap();
        for name in ["shm0", "shm1", "other"] {
            fs::write(shm_dir.join(name), "x").unwrap();
        }

        clean_environment(&shm_dir, &log_dir).unwrap();

        assert!(!shm_dir.join("shm0").exists());
        assert!(!shm_dir.join("shm1").exists());
        assert!(shm_dir.join("other").exists());
        assert!(!log_dir.exists());
    }

    #[test]
    fn clean_succeeds_when_nothing_exists() {
        let dir = TempDir::new().unwrap();

        clean_environment(&dir.path().join("shm"), &dir.path().join("logs")).unwrap();
    }

    #[test]
    fn clean_refuses_unsafe_log_directories() {
        let dir = TempDir::new().unwrap();
        for log_dir in ["/", "", "relative/logs"] {
            let result = clean_environment(dir.path(), Path::new(log_dir));
            assert!(result.is_err(), "{log_dir:?} should be refused");
        }
    }

    #[test]
    fn clean_refuses_before_removing_anything() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("shm0"), "x").unwrap();

        assert!(clean_environment(dir.path(), Path::new("/")).is_err());

        assert!(dir.path().join("shm0").exists());
    }
}
