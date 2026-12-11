//! Tests how the daemon corrects the system clock, when it starts and while it runs.
//!
//! Stops chronyd, then runs the cases in `CASES` in order. Each case starts a fresh daemon and
//! injects a step into `CLOCK_REALTIME`, either before the daemon starts or once it runs in steady
//! state, and checks that:
//!
//! 1. At startup the daemon steps a large offset and slews a small one, and while it runs it slews
//!    any offset. A step moves `CLOCK_REALTIME` minus `CLOCK_MONOTONIC` by the step, and a slew
//!    leaves it where it was.
//! 2. `CLOCK_REALTIME` then gets inside the client's error bound and within 1 ms of its midpoint,
//!    checked every 10 s: within 1 minute after a step, and 3 minutes after a slew.
//! 3. After the daemon stops, `synchronization.log` has one `system_clock_step` for a step, and
//!    none for a slew.
//!
//! The test sees the daemon from outside, which limits how exactly it can check the step. It knows
//! only the step it injected, so it compares the daemon's step with that within a tolerance. And it
//! checks the clock against the client's latest bound, while the daemon steps with its initial
//! clock parameters, so the time limits leave room for the daemon to slew the difference.
//!
//! The first failure stops the run, and so do Ctrl-C, SIGTERM and SIGHUP. Either way ClockBound
//! is stopped, and chronyd is started again (or left as it was, with
//! `--restore-prior-chronyd-state`), which brings the clock back. Each case's daemon logs are kept
//! in `system-clock/<case>/`.
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use clap::Parser;
use clock_bound::{Client, ClockStatus, OpenErrorKind, TimeWindow};
use nix::libc;
use nix::sys::time::{TimeSpec, TimeValLike};
use nix::time::{ClockId, clock_gettime};
use tokio::signal::unix::SignalKind;
use tracing::{info, warn};

use crate::runtime::{
    ChronydGuard, ClockboundOptions, RuntimeArgs, clean_clockbound_environment, spawn_clockbound,
    stop_chronyd,
};

/// Time allowed after the daemon starts for the client to read `Synchronized`.
const TIME_LIMIT_FOR_STARTUP_SYNCHRONIZATION: Duration = Duration::from_secs(20);
/// Interval between client reads while the daemon starts.
const INTERVAL_BETWEEN_CLIENT_READS: Duration = Duration::from_millis(100);
/// Time to wait after the client first reads `Synchronized`, before a step is injected while the
/// daemon runs. If the daemon writes shm1 before it adjusts the clock, the client can read
/// `Synchronized` before that update's adjustment. The daemon does both in one call, so by then it
/// has left `Initializing`, the only state in which it steps.
const WAIT_AFTER_STARTUP_SYNCHRONIZATION: Duration = Duration::from_secs(1);
/// Time allowed for `CLOCK_REALTIME` to pass the error bound check before a step is injected while
/// the daemon runs.
const TIME_LIMIT_FOR_CONVERGENCE_BEFORE_INJECTION: Duration = Duration::from_secs(60);
/// Interval between checks of `CLOCK_REALTIME` against the client's error bound.
const INTERVAL_BETWEEN_CLOCK_REALTIME_CHECKS: Duration = Duration::from_secs(10);
/// Time allowed for a stepped clock to pass the error bound check. The daemon steps with its
/// initial clock parameters, but each check reads the client's bound from its latest ones.
/// When those differ by more than the check allows, the daemon slews the rest, which takes time.
const TIME_LIMIT_FOR_STEP_CASE_CONVERGENCE: Duration = Duration::from_secs(60);
/// Time allowed for a slewed clock to pass the error bound check.
const TIME_LIMIT_FOR_SLEW_CASE_CONVERGENCE: Duration = Duration::from_secs(180);
/// Tolerance, in nanoseconds, on a step case's step: how far it moved
/// `CLOCK_REALTIME - CLOCK_MONOTONIC`, and its logged `step_ns`. The daemon steps by the offset it
/// measures against its initial clock parameters. The test knows only the injected step, not
/// `CLOCK_REALTIME`'s offset before the injection or true time, so this covers the difference. In
/// two CI runs, the step differed from the injected step by as much as 1.5 ms.
const TOLERANCE_FOR_STEP_CASE_NS: i64 = 5_000_000;
/// Tolerance, in nanoseconds, on how far a slew case moved `CLOCK_REALTIME - CLOCK_MONOTONIC`. A
/// slew leaves it where it was, so this covers the errors from our reads, where each reading is
/// off by up to half the time between its two `CLOCK_MONOTONIC` reads. In two CI runs, a slew case
/// moved it by as much as 6 ns.
const TOLERANCE_FOR_SLEW_CASE_NS: i64 = 1_000;
/// The bound can grow wide, as when the daemon keeps early clock parameters. In addition to being
/// inside the bound, we also require `CLOCK_REALTIME` to be within this many nanoseconds of the
/// bound's midpoint.
const MAX_REALTIME_OFFSET_FROM_MIDPOINT_NS: i64 = 1_000_000;
/// File name of the daemon's synchronization stream.
const SYNCHRONIZATION_LOG_FILE_NAME: &str = "synchronization.log";
/// Directory, under the current one, that keeps a copy of each case's daemon logs in `<case>/`.
/// Replaced on each run.
const DIRECTORY_FOR_DAEMON_LOG_COPIES: &str = "system-clock";

/// How the daemon must correct the offset a case starts with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Correction {
    /// One `system_clock_step` that moves `CLOCK_REALTIME` back by the injected step.
    Step,
    /// The kernel slews the injected step away.
    Slew,
}

/// When a case injects its step into `CLOCK_REALTIME`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InjectionPoint {
    /// Before the daemon starts, so that its startup correction handles the step.
    BeforeStartup,
    /// Once the daemon runs and `CLOCK_REALTIME` passes the error bound check.
    WhileRunning,
}

/// The step a case injects into `CLOCK_REALTIME`, when, and how the daemon must correct it.
#[derive(Debug, Clone, Copy)]
struct Case {
    name: &'static str,
    injected_step_ns: i64,
    injection_point: InjectionPoint,
    correction: Correction,
}

impl Case {
    /// How far the daemon must step `CLOCK_REALTIME`, in nanoseconds: back by the injected step for
    /// a step, and 0 for a slew.
    fn expected_step_ns(&self) -> i64 {
        match self.correction {
            Correction::Step => -self.injected_step_ns,
            Correction::Slew => 0,
        }
    }

    /// Tolerance, in nanoseconds, on how far the daemon steps `CLOCK_REALTIME`.
    fn tolerance_for_step_ns(&self) -> i64 {
        match self.correction {
            Correction::Step => TOLERANCE_FOR_STEP_CASE_NS,
            Correction::Slew => TOLERANCE_FOR_SLEW_CASE_NS,
        }
    }

    /// Time allowed for `CLOCK_REALTIME` to pass the error bound check.
    fn time_limit_for_convergence(&self) -> Duration {
        match self.correction {
            Correction::Step => TIME_LIMIT_FOR_STEP_CASE_CONVERGENCE,
            Correction::Slew => TIME_LIMIT_FOR_SLEW_CASE_CONVERGENCE,
        }
    }
}

/// The cases, run in this order.
///
/// At startup the daemon steps an offset over its threshold, `Timex::MAX_PHASE_OFFSET` (100 ms),
/// and slews the rest. ±75 ms must slew and ±450 ms must step, so the threshold must stay between
/// 75 ms and 450 ms.
///
/// A running daemon slews every offset, including one past the threshold, so the last two cases
/// inject ±450 ms once it runs and must slew it.
///
/// The kernel keeps the frequency the daemon's PLL set after the daemon stops, so each case
/// starts from the frequency the previous one left. Steps come first, so that they start from
/// chronyd's.
const CASES: [Case; 6] = [
    Case {
        name: "offset_ahead_past_slew_limit_is_stepped",
        injected_step_ns: 450_000_000,
        injection_point: InjectionPoint::BeforeStartup,
        correction: Correction::Step,
    },
    Case {
        name: "offset_behind_past_slew_limit_is_stepped",
        injected_step_ns: -450_000_000,
        injection_point: InjectionPoint::BeforeStartup,
        correction: Correction::Step,
    },
    Case {
        name: "small_offset_ahead_is_slewed",
        injected_step_ns: 75_000_000,
        injection_point: InjectionPoint::BeforeStartup,
        correction: Correction::Slew,
    },
    Case {
        name: "small_offset_behind_is_slewed",
        injected_step_ns: -75_000_000,
        injection_point: InjectionPoint::BeforeStartup,
        correction: Correction::Slew,
    },
    Case {
        name: "offset_ahead_past_slew_limit_while_running_is_slewed",
        injected_step_ns: 450_000_000,
        injection_point: InjectionPoint::WhileRunning,
        correction: Correction::Slew,
    },
    Case {
        name: "offset_behind_past_slew_limit_while_running_is_slewed",
        injected_step_ns: -450_000_000,
        injection_point: InjectionPoint::WhileRunning,
        correction: Correction::Slew,
    },
];

/// Arguments of the `system-clock` subcommand.
#[derive(Debug, Parser)]
pub struct Args {
    /// Path to the `clockbound` binary.
    #[clap(long, default_value = "target/release/clockbound")]
    clockbound: PathBuf,
    /// Configuration file for the ClockBound daemon. It must enable `[logging.synchronization]`,
    /// which the test reads, with `log_directory` set to `--log-directory`.
    #[clap(long)]
    configuration: Option<PathBuf>,
    /// Run the ClockBound daemon with `--verbose`.
    #[clap(long)]
    verbose: bool,
    /// Log directory of the daemon. Removed, with everything in it, before each case.
    #[clap(long, default_value = "/var/log/clockbound")]
    log_directory: PathBuf,
    #[clap(flatten)]
    runtime: RuntimeArgs,
}

/// Run the test.
///
/// # Errors
///
/// Returns an error if a check fails, if the run is interrupted by Ctrl-C, SIGTERM or SIGHUP, or
/// if chronyd, ClockBound or the system clock cannot be controlled. Either way, ClockBound is
/// stopped and chronyd is put back.
pub fn run(args: &Args) -> Result<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("failed to build the Tokio runtime")?
        .block_on(async {
            // Ctrl-C, SIGTERM and SIGHUP drop `run_test`, so that its guards stop ClockBound and
            // put chronyd back. Creating a `signal` listener installs its handler at once, and
            // `biased;` polls the Ctrl-C branch first, so that all three are handled before
            // `run_test` changes anything.
            let mut terminate = tokio::signal::unix::signal(SignalKind::terminate())
                .context("failed to listen for SIGTERM")?;
            let mut hangup = tokio::signal::unix::signal(SignalKind::hangup())
                .context("failed to listen for SIGHUP")?;
            tokio::select! {
                biased;
                signal = tokio::signal::ctrl_c() => {
                    signal.context("failed to listen for Ctrl-C")?;
                    Err(anyhow!("interrupted by Ctrl-C"))
                }
                _ = terminate.recv() => Err(anyhow!("interrupted by SIGTERM")),
                _ = hangup.recv() => Err(anyhow!("interrupted by SIGHUP")),
                result = run_test(args) => result,
            }
        })
}

async fn run_test(args: &Args) -> Result<()> {
    let daemon_logs = DaemonLogs::new(&args.log_directory);
    daemon_logs.reset_copies_directory()?;
    // Dropped after every case's ClockBound guard, so chronyd starts after ClockBound has stopped.
    let chronyd = stop_chronyd(args.runtime.restore_policy())?;
    for case in &CASES {
        info!(
            case = case.name,
            injected_step_ns = case.injected_step_ns,
            injection_point = ?case.injection_point,
            correction = ?case.correction,
            "case started"
        );
        let result = run_case(args, &chronyd, &daemon_logs, case).await;
        daemon_logs.copy_for_case(case.name);
        result.with_context(|| format!("case {} failed", case.name))?;
        info!(case = case.name, "case passed");
    }
    Ok(())
}

/// Starts a fresh daemon, injects a step into `CLOCK_REALTIME` before it starts or once it runs in
/// steady state, and checks how the daemon corrects the clock.
#[tracing::instrument(skip_all, fields(case = case.name))]
async fn run_case(
    args: &Args,
    chronyd: &ChronydGuard,
    daemon_logs: &DaemonLogs,
    case: &Case,
) -> Result<()> {
    // Removes shm1, which keeps the previous daemon's status, and the daemon's log directory.
    clean_clockbound_environment(&args.log_directory)?;
    if case.injection_point == InjectionPoint::BeforeStartup {
        inject_realtime_step(case.injected_step_ns)?;
    }
    let mut realtime_minus_monotonic_before_correction_ns = realtime_minus_monotonic_ns()?;

    let clockbound = spawn_clockbound(chronyd, &clockbound_options(args))?;
    let mut client = wait_for_synchronized(
        TIME_LIMIT_FOR_STARTUP_SYNCHRONIZATION,
        INTERVAL_BETWEEN_CLIENT_READS,
    )
    .await?;
    if case.injection_point == InjectionPoint::WhileRunning {
        tokio::time::sleep(WAIT_AFTER_STARTUP_SYNCHRONIZATION).await;
        check_convergence(&mut client, TIME_LIMIT_FOR_CONVERGENCE_BEFORE_INJECTION)
            .await
            .context("CLOCK_REALTIME was not in steady state before the injection")?;
        inject_realtime_step(case.injected_step_ns)?;
        realtime_minus_monotonic_before_correction_ns = realtime_minus_monotonic_ns()?;
    }
    let convergence = check_convergence(&mut client, case.time_limit_for_convergence()).await;
    clockbound.shutdown().await?;

    // The two readings bracket the daemon's correction of the injected step, so its step falls
    // between them whenever it takes one. `check_logged_steps` also covers the startup of a daemon
    // that a step is injected into while it runs.
    let realtime_minus_monotonic_after_daemon_ns = realtime_minus_monotonic_ns()?;
    // The step check comes first: a missing or wrong step also keeps the clock out of the bound.
    check_correction(
        case.expected_step_ns(),
        case.tolerance_for_step_ns(),
        realtime_minus_monotonic_after_daemon_ns - realtime_minus_monotonic_before_correction_ns,
    )?;
    convergence?;
    check_logged_steps(&daemon_logs.logged_step_ns()?, case)
}

/// Checks that `CLOCK_REALTIME - CLOCK_MONOTONIC` moved by `expected_step_ns`, within
/// `tolerance_ns`, while the daemon corrected the injected step.
fn check_correction(expected_step_ns: i64, tolerance_ns: i64, observed_step_ns: i64) -> Result<()> {
    info!(
        observed_step_ns,
        expected_step_ns,
        tolerance_ns,
        "CLOCK_REALTIME - CLOCK_MONOTONIC moved while the daemon corrected the injected step"
    );
    if (observed_step_ns - expected_step_ns).abs() > tolerance_ns {
        bail!(
            "expected CLOCK_REALTIME - CLOCK_MONOTONIC to move by {expected_step_ns} ns, within \
             {tolerance_ns} ns, while the daemon corrected the injected step, but it moved by \
             {observed_step_ns} ns"
        );
    }
    Ok(())
}

/// Waits for `CLOCK_REALTIME` to pass the error bound check, within `time_limit`.
async fn check_convergence(client: &mut Client, time_limit: Duration) -> Result<()> {
    let time_to_convergence = wait_for_realtime_inside_error_bound(
        client,
        INTERVAL_BETWEEN_CLOCK_REALTIME_CHECKS,
        time_limit,
    )
    .await?;
    info!(
        ?time_to_convergence,
        "CLOCK_REALTIME passed the error bound check"
    );
    Ok(())
}

/// Checks the `step_ns` of the `system_clock_step` lines the daemon logged. A step case needs
/// exactly one, within `TOLERANCE_FOR_STEP_CASE_NS` of the expected step. A slew case needs none.
fn check_logged_steps(steps: &[i64], case: &Case) -> Result<()> {
    let expected_step_ns = case.expected_step_ns();
    match case.correction {
        Correction::Step => match steps {
            [step_ns] if (step_ns - expected_step_ns).abs() <= TOLERANCE_FOR_STEP_CASE_NS => Ok(()),
            _ => bail!(
                "expected one system_clock_step within {TOLERANCE_FOR_STEP_CASE_NS} ns of \
                 {expected_step_ns} ns in {SYNCHRONIZATION_LOG_FILE_NAME}, found step_ns {steps:?}"
            ),
        },
        Correction::Slew if steps.is_empty() => Ok(()),
        Correction::Slew => bail!(
            "expected no system_clock_step in {SYNCHRONIZATION_LOG_FILE_NAME}, found step_ns \
             {steps:?}"
        ),
    }
}

/// Daemon options from the command line.
fn clockbound_options(args: &Args) -> ClockboundOptions {
    let mut options = ClockboundOptions::new(&args.clockbound);
    options.verbose = args.verbose;
    options.configuration.clone_from(&args.configuration);
    options
        .log_file
        .clone_from(&args.runtime.clockbound_log_file);
    options
}

/// Creates a client and reads it until it reports `Synchronized`, retrying every `interval`
/// while the daemon starts, for up to `time_limit`.
///
/// `Client::new` is retried on `SegmentNotInitialized`, which a segment reports until the daemon's
/// first write, and on `SegmentVersionNotSupported`, which a client can see in the short window
/// after the daemon has wiped the segment and before it stores the version.
async fn wait_for_synchronized(time_limit: Duration, interval: Duration) -> Result<Client> {
    let deadline = Instant::now() + time_limit;
    loop {
        let reason = match Client::new() {
            Ok(mut client) => match client.now() {
                Ok(window) if window.clock_status == ClockStatus::Synchronized => {
                    return Ok(client);
                }
                Ok(window) => format!("the client reported {:?}", window.clock_status),
                Err(error) => format!("a client read failed: {error:?}"),
            },
            Err(error)
                if matches!(
                    error.kind(),
                    OpenErrorKind::SegmentNotInitialized
                        | OpenErrorKind::SegmentVersionNotSupported
                ) =>
            {
                format!("Client::new failed: {error:?}")
            }
            Err(error) => bail!("Client::new failed: {error:?}"),
        };
        if Instant::now() >= deadline {
            bail!(
                "no Synchronized read within {time_limit:?} of the daemon starting. Last: \
                 {reason}. If the daemon exited, its log file says why"
            );
        }
        tokio::time::sleep(interval).await;
    }
}

/// A check of `CLOCK_REALTIME` against the client's error bound.
#[derive(Debug)]
#[expect(
    clippy::struct_field_names,
    reason = "each field is a time in nanoseconds"
)]
struct RealTimeAgainstErrorBound {
    /// `earliest` from the client read before `CLOCK_REALTIME`, in nanoseconds.
    earliest_ns: i64,
    /// `latest` from the client read after `CLOCK_REALTIME`, in nanoseconds.
    latest_ns: i64,
    /// `CLOCK_REALTIME`, in nanoseconds.
    realtime_ns: i64,
}

impl RealTimeAgainstErrorBound {
    /// From a client read, a `CLOCK_REALTIME` read, and another client read.
    fn from_reads(before: &TimeWindow, realtime: TimeSpec, after: &TimeWindow) -> Self {
        Self {
            earliest_ns: before.earliest.num_nanoseconds(),
            latest_ns: after.latest.num_nanoseconds(),
            realtime_ns: realtime.num_nanoseconds(),
        }
    }

    /// `CLOCK_REALTIME` minus the midpoint of `earliest_ns` and `latest_ns`, in nanoseconds.
    fn realtime_offset_from_midpoint_ns(&self) -> i64 {
        self.realtime_ns - self.earliest_ns.midpoint(self.latest_ns)
    }

    /// Whether `CLOCK_REALTIME` is inside the bound and within
    /// `MAX_REALTIME_OFFSET_FROM_MIDPOINT_NS` of its midpoint.
    fn passes(&self) -> bool {
        (self.earliest_ns..=self.latest_ns).contains(&self.realtime_ns)
            && self.realtime_offset_from_midpoint_ns().abs() <= MAX_REALTIME_OFFSET_FROM_MIDPOINT_NS
    }
}

/// Checks `CLOCK_REALTIME` against the client's error bound every `interval` until a check passes,
/// and returns how long that took. The last check is at `limit`, and the wait fails if that check
/// doesn't pass. Every check is logged.
async fn wait_for_realtime_inside_error_bound(
    client: &mut Client,
    interval: Duration,
    limit: Duration,
) -> Result<Duration> {
    let start = Instant::now();
    loop {
        let before = synchronized_now(client)?;
        let realtime =
            clock_gettime(ClockId::CLOCK_REALTIME).context("failed to read CLOCK_REALTIME")?;
        let after = synchronized_now(client)?;
        let check = RealTimeAgainstErrorBound::from_reads(&before, realtime, &after);
        info!(
            elapsed = ?start.elapsed(),
            realtime_offset_from_midpoint_ns = check.realtime_offset_from_midpoint_ns(),
            earliest_ns = check.earliest_ns,
            latest_ns = check.latest_ns,
            passed = check.passes(),
            "checked CLOCK_REALTIME against the client's error bound"
        );
        if check.passes() {
            return Ok(start.elapsed());
        }
        let elapsed = start.elapsed();
        if elapsed >= limit {
            bail!("CLOCK_REALTIME did not pass the error bound check within {limit:?}");
        }
        tokio::time::sleep(interval.min(limit.saturating_sub(elapsed))).await;
    }
}

/// Reads the client, failing unless it reports `Synchronized`.
fn synchronized_now(client: &mut Client) -> Result<TimeWindow> {
    let window = client
        .now()
        .map_err(|error| anyhow!("a client read failed: {error:?}"))?;
    if window.clock_status != ClockStatus::Synchronized {
        bail!(
            "the client reported {:?}, expected Synchronized",
            window.clock_status
        );
    }
    Ok(window)
}

/// `CLOCK_REALTIME` minus `CLOCK_MONOTONIC`, in nanoseconds. Only a jump changes it: both clocks
/// take the same frequency adjustments, and only `CLOCK_REALTIME` takes jumps
/// (`clock_gettime(2)`).
///
/// `CLOCK_MONOTONIC` is read on both sides of `CLOCK_REALTIME`, and the midpoint used, as the
/// daemon's `get_offset_and_rtt` does. The result is off by at most half the time between the two
/// `CLOCK_MONOTONIC` reads.
fn realtime_minus_monotonic_ns() -> Result<i64> {
    let monotonic_before = read_clock(ClockId::CLOCK_MONOTONIC)?;
    let realtime = read_clock(ClockId::CLOCK_REALTIME)?;
    let monotonic_after = read_clock(ClockId::CLOCK_MONOTONIC)?;
    Ok(realtime - monotonic_before.midpoint(monotonic_after))
}

fn read_clock(clock: ClockId) -> Result<i64> {
    let time = clock_gettime(clock).with_context(|| format!("failed to read {clock:?}"))?;
    Ok(time.num_nanoseconds())
}

/// Steps `CLOCK_REALTIME` by `injected_step_ns` with `ntp_adjtime(ADJ_SETOFFSET)`.
///
/// The kernel adds the step to the current time under its own lock, so the clock moves by exactly
/// `injected_step_ns`.
fn inject_realtime_step(injected_step_ns: i64) -> Result<()> {
    // SAFETY: `timex` is a C struct of integers, for which all bits zero is a valid value.
    let mut timex: libc::timex = unsafe { std::mem::zeroed() };
    timex.modes = libc::ADJ_SETOFFSET | libc::MOD_NANO;
    // With `MOD_NANO`, the kernel reads `tv_usec` as nanoseconds, and rejects a negative value.
    // `TimeSpec` keeps `tv_nsec` in `0..1_000_000_000`, borrowing a second for a negative step.
    let step = TimeSpec::nanoseconds(injected_step_ns);
    timex.time = libc::timeval {
        tv_sec: step.tv_sec(),
        tv_usec: step.tv_nsec(),
    };
    // SAFETY: `timex` is a valid, exclusive reference for the whole call.
    if unsafe { libc::ntp_adjtime(&raw mut timex) } == -1 {
        return Err(std::io::Error::last_os_error())
            .context("failed to inject a CLOCK_REALTIME step with ntp_adjtime");
    }
    info!(injected_step_ns, "injected a CLOCK_REALTIME step");
    Ok(())
}

/// The daemon's log files, and the copies the test keeps of them.
struct DaemonLogs {
    /// The daemon's log directory, `--log-directory`.
    log_directory: PathBuf,
    /// The directory that keeps a copy of each case's daemon logs, in `<case>/`.
    copies_directory: PathBuf,
}

impl DaemonLogs {
    fn new(log_directory: &Path) -> Self {
        Self {
            log_directory: log_directory.to_path_buf(),
            copies_directory: PathBuf::from(DIRECTORY_FOR_DAEMON_LOG_COPIES),
        }
    }

    /// The `step_ns` of every `system_clock_step` line in the synchronization log.
    fn logged_step_ns(&self) -> Result<Vec<i64>> {
        let path = self.log_directory.join(SYNCHRONIZATION_LOG_FILE_NAME);
        let contents = match fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => bail!(
                "{} does not exist. The daemon writes it only when its configuration enables \
                 `[logging.synchronization]` and sets `log_directory`, which must be \
                 --log-directory ({}). For example, pass --configuration \
                 clock-bound/assets/example-config-logging-only.toml",
                path.display(),
                self.log_directory.display()
            ),
            Err(error) => {
                return Err(error).with_context(|| format!("failed to read {}", path.display()));
            }
        };
        Self::parse_step_ns(&contents)
            .with_context(|| format!("failed to parse {}", path.display()))
    }

    fn parse_step_ns(contents: &str) -> Result<Vec<i64>> {
        let mut steps = Vec::new();
        for (index, line) in contents.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let entry: serde_json::Value = serde_json::from_str(line)
                .with_context(|| format!("line {} is not JSON", index + 1))?;
            if entry["event"] == "system_clock_step" {
                let step_ns = entry["system_clock_step"]["step_ns"]
                    .as_i64()
                    .with_context(|| {
                        format!("line {} has no system_clock_step.step_ns", index + 1)
                    })?;
                steps.push(step_ns);
            }
        }
        Ok(steps)
    }

    /// Removes the copies an earlier run kept, so that CI keeps only this run's.
    fn reset_copies_directory(&self) -> Result<()> {
        match fs::remove_dir_all(&self.copies_directory) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error)
                .with_context(|| format!("failed to remove {}", self.copies_directory.display())),
        }
    }

    /// Copies the daemon's log files into `<case_name>/` under the copies directory, for CI to
    /// keep. The next case's cleanup deletes the originals. Best effort.
    fn copy_for_case(&self, case_name: &str) {
        let entries = match fs::read_dir(&self.log_directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Err(error) => {
                warn!(
                    ?error,
                    log_directory = ?self.log_directory,
                    "failed to list the daemon's log files"
                );
                return;
            }
        };
        let case_copies_directory = self.copies_directory.join(case_name);
        if let Err(error) = fs::create_dir_all(&case_copies_directory) {
            warn!(
                ?error,
                ?case_copies_directory,
                "failed to create the case's copies directory"
            );
            return;
        }
        for entry in entries.flatten() {
            let source = entry.path();
            if !source.is_file() {
                continue;
            }
            let target = case_copies_directory.join(entry.file_name());
            if let Err(error) = fs::copy(&source, &target) {
                warn!(?error, ?source, ?target, "failed to copy a daemon log file");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use indoc::indoc;

    use super::*;

    fn synchronized_window(earliest_ns: i64, latest_ns: i64) -> TimeWindow {
        TimeWindow {
            earliest: TimeSpec::nanoseconds(earliest_ns),
            latest: TimeSpec::nanoseconds(latest_ns),
            clock_status: ClockStatus::Synchronized,
        }
    }

    #[test]
    fn a_check_brackets_realtime_between_the_two_reads() {
        // The bound runs from the first window's earliest to the second window's latest.
        let before = synchronized_window(100, 300);
        let after = synchronized_window(110, 310);
        let check = |realtime_ns| {
            RealTimeAgainstErrorBound::from_reads(
                &before,
                TimeSpec::nanoseconds(realtime_ns),
                &after,
            )
        };
        let inside = check(250);
        assert!(inside.passes());
        assert_eq!(
            (
                inside.earliest_ns,
                inside.latest_ns,
                inside.realtime_offset_from_midpoint_ns()
            ),
            (100, 310, 45)
        );
        assert_eq!(check(150).realtime_offset_from_midpoint_ns(), -55);
        // Both edges count as inside.
        assert!(check(100).passes());
        assert!(check(310).passes());
        assert!(!check(99).passes());
        assert!(!check(311).passes());
    }

    #[test]
    fn a_check_needs_realtime_within_the_max_offset_of_a_wider_bound_midpoint() {
        // A bound of +-5 ms around 0, wider than the max offset from its midpoint.
        let window = synchronized_window(-5_000_000, 5_000_000);
        let passes = |realtime_ns| {
            RealTimeAgainstErrorBound::from_reads(
                &window,
                TimeSpec::nanoseconds(realtime_ns),
                &window,
            )
            .passes()
        };
        assert!(passes(MAX_REALTIME_OFFSET_FROM_MIDPOINT_NS));
        assert!(passes(-MAX_REALTIME_OFFSET_FROM_MIDPOINT_NS));
        assert!(!passes(MAX_REALTIME_OFFSET_FROM_MIDPOINT_NS + 1));
        assert!(!passes(-MAX_REALTIME_OFFSET_FROM_MIDPOINT_NS - 1));
    }

    #[test]
    fn parse_step_ns_reads_only_system_clock_step_lines() {
        let log = indoc! {r#"
            {"timestamp":"2026-11-25T17:00:00.000000000Z","event":"daemon_started","daemon_started":{"message":"ClockBound daemon started"},"version":"3.0.0"}
            {"timestamp":"2026-11-25T17:00:00.100000000Z","event":"system_clock_step","system_clock_step":{"step_ns":-450012345},"version":"3.0.0"}
            {"timestamp":"2026-11-25T17:00:00.100000001Z","event":"clock_status_change","clock_status_change":{"from":"UNKNOWN","to":"SYNCHRONIZED"},"version":"3.0.0"}
        "#};
        assert_eq!(DaemonLogs::parse_step_ns(log).unwrap(), vec![-450_012_345]);
        assert!(DaemonLogs::parse_step_ns("not json\n").is_err());
        let no_step_ns = r#"{"event":"system_clock_step","system_clock_step":{}}"#;
        assert!(DaemonLogs::parse_step_ns(no_step_ns).is_err());
    }

    #[test]
    fn parse_step_ns_returns_every_step_in_order_and_skips_blank_lines() {
        let log = concat!(
            r#"{"event":"system_clock_step","system_clock_step":{"step_ns":-450000000}}"#,
            "\n\n   \n",
            r#"{"event":"system_clock_step","system_clock_step":{"step_ns":75000000}}"#,
            "\n",
        );
        assert_eq!(
            DaemonLogs::parse_step_ns(log).unwrap(),
            vec![-450_000_000, 75_000_000]
        );
        assert_eq!(DaemonLogs::parse_step_ns("").unwrap(), Vec::<i64>::new());
        let not_an_integer = r#"{"event":"system_clock_step","system_clock_step":{"step_ns":"1"}}"#;
        assert!(DaemonLogs::parse_step_ns(not_an_integer).is_err());
    }

    #[test]
    fn a_missing_synchronization_log_names_both_settings() {
        let directory = tempfile::tempdir().unwrap();
        let error = DaemonLogs::new(directory.path())
            .logged_step_ns()
            .unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("[logging.synchronization]"));
        assert!(message.contains("--log-directory"));
    }

    #[test]
    fn logged_step_ns_reads_the_synchronization_log() {
        let directory = tempfile::tempdir().unwrap();
        let line = r#"{"event":"system_clock_step","system_clock_step":{"step_ns":-450000000}}"#;
        let path = directory.path().join(SYNCHRONIZATION_LOG_FILE_NAME);
        fs::write(path, format!("{line}\n")).unwrap();
        let steps = DaemonLogs::new(directory.path()).logged_step_ns().unwrap();
        assert_eq!(steps, vec![-450_000_000]);
    }

    #[test]
    fn copy_for_case_includes_every_log_file() {
        let logs = tempfile::tempdir().unwrap();
        fs::write(logs.path().join(SYNCHRONIZATION_LOG_FILE_NAME), "{}\n").unwrap();
        fs::write(logs.path().join("ffevents.log"), "{}\n").unwrap();
        let copies = tempfile::tempdir().unwrap();
        let daemon_logs = DaemonLogs {
            log_directory: logs.path().to_path_buf(),
            copies_directory: copies.path().to_path_buf(),
        };
        daemon_logs.copy_for_case("small_offset_ahead_is_slewed");
        let case = copies.path().join("small_offset_ahead_is_slewed");
        assert!(case.join(SYNCHRONIZATION_LOG_FILE_NAME).is_file());
        assert!(case.join("ffevents.log").is_file());
        // A missing log directory leaves nothing to copy, and creates no case directory.
        let missing = DaemonLogs {
            log_directory: logs.path().join("missing"),
            copies_directory: copies.path().to_path_buf(),
        };
        missing.copy_for_case("small_offset_behind_is_slewed");
        assert!(!copies.path().join("small_offset_behind_is_slewed").exists());
    }

    #[test]
    fn reset_copies_directory_succeeds_when_there_is_nothing_to_remove() {
        let parent = tempfile::tempdir().unwrap();
        let daemon_logs = DaemonLogs {
            log_directory: parent.path().join("logs"),
            copies_directory: parent.path().join(DIRECTORY_FOR_DAEMON_LOG_COPIES),
        };
        daemon_logs.reset_copies_directory().unwrap();
    }

    const STEP_CASE: Case = Case {
        name: "step",
        injected_step_ns: 450_000_000,
        injection_point: InjectionPoint::BeforeStartup,
        correction: Correction::Step,
    };
    const SLEW_CASE: Case = Case {
        name: "slew",
        injected_step_ns: 75_000_000,
        injection_point: InjectionPoint::BeforeStartup,
        correction: Correction::Slew,
    };

    #[test]
    fn a_step_case_needs_exactly_one_logged_step_within_the_tolerance() {
        let expected_ns = STEP_CASE.expected_step_ns();
        let passes = |steps_ns: &[i64]| check_logged_steps(steps_ns, &STEP_CASE).is_ok();
        assert!(passes(&[expected_ns]));
        assert!(passes(&[expected_ns + TOLERANCE_FOR_STEP_CASE_NS]));
        assert!(passes(&[expected_ns - TOLERANCE_FOR_STEP_CASE_NS]));
        assert!(!passes(&[expected_ns + TOLERANCE_FOR_STEP_CASE_NS + 1]));
        assert!(!passes(&[-expected_ns]));
        assert!(!passes(&[]));
        assert!(!passes(&[expected_ns, expected_ns]));
    }

    #[test]
    fn a_slew_case_needs_no_logged_step() {
        assert!(check_logged_steps(&[], &SLEW_CASE).is_ok());
        assert!(check_logged_steps(&[-SLEW_CASE.injected_step_ns], &SLEW_CASE).is_err());
    }

    #[test]
    fn check_correction_allows_each_case_its_tolerance_around_the_expected_step() {
        let passes = |case: &Case, observed_step_ns| {
            check_correction(
                case.expected_step_ns(),
                case.tolerance_for_step_ns(),
                observed_step_ns,
            )
            .is_ok()
        };
        let step_ns = STEP_CASE.expected_step_ns();
        assert!(passes(&STEP_CASE, step_ns + TOLERANCE_FOR_STEP_CASE_NS));
        assert!(passes(&STEP_CASE, step_ns - TOLERANCE_FOR_STEP_CASE_NS));
        assert!(!passes(
            &STEP_CASE,
            step_ns - TOLERANCE_FOR_STEP_CASE_NS - 1
        ));
        assert!(!passes(&STEP_CASE, 0));
        assert!(passes(&SLEW_CASE, TOLERANCE_FOR_SLEW_CASE_NS));
        assert!(passes(&SLEW_CASE, -TOLERANCE_FOR_SLEW_CASE_NS));
        assert!(!passes(&SLEW_CASE, TOLERANCE_FOR_SLEW_CASE_NS + 1));
        assert!(!passes(&SLEW_CASE, -SLEW_CASE.injected_step_ns));
    }

    #[test]
    fn a_case_expects_a_step_back_by_its_injected_step_or_none() {
        assert_eq!(STEP_CASE.expected_step_ns(), -450_000_000);
        assert_eq!(SLEW_CASE.expected_step_ns(), 0);
    }

    #[test]
    fn the_cases_bracket_the_step_threshold_and_run_in_order() {
        // The daemon's step threshold, `Timex::MAX_PHASE_OFFSET`.
        const STEP_THRESHOLD_NS: i64 = 100_000_000;
        for case in &CASES {
            let injected_ns = case.injected_step_ns.abs();
            match (case.injection_point, case.correction) {
                (InjectionPoint::BeforeStartup, Correction::Step)
                | (InjectionPoint::WhileRunning, Correction::Slew) => {
                    assert!(injected_ns > STEP_THRESHOLD_NS, "{}", case.name);
                }
                (InjectionPoint::BeforeStartup, Correction::Slew) => {
                    assert!(injected_ns < STEP_THRESHOLD_NS, "{}", case.name);
                }
                (InjectionPoint::WhileRunning, Correction::Step) => {
                    panic!("a running daemon never steps: {}", case.name);
                }
            }
        }
        // Steps first, then slews, with the cases injected while the daemon runs last.
        let first_slew = CASES
            .iter()
            .position(|case| case.correction == Correction::Slew)
            .unwrap();
        assert!(
            CASES[first_slew..]
                .iter()
                .all(|case| case.correction == Correction::Slew)
        );
        let first_while_running = CASES
            .iter()
            .position(|case| case.injection_point == InjectionPoint::WhileRunning)
            .unwrap();
        assert!(
            CASES[first_while_running..]
                .iter()
                .all(|case| case.injection_point == InjectionPoint::WhileRunning)
        );
        let names: std::collections::HashSet<_> = CASES.iter().map(|case| case.name).collect();
        assert_eq!(names.len(), CASES.len());
    }
}
