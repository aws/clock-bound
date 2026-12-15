//! Tests the `cbctl sources` command against a daemon that the test starts itself.
//!
//! Stops chronyd, then runs the cases in `CASES` in order. Each case starts a fresh daemon with
//! the sources stream in [`LOG_DIRECTORY`], waits for its periodic `sources.log` snapshots, and
//! checks that:
//!
//! 1. Every snapshot holds the invariants in `expected`, and counters never go backwards.
//! 2. The `cbctl sources` table matches the snapshot its footer names.
//! 3. The snapshot describes the sources the daemon was given.
//! 4. Without `--log-dir`, `cbctl sources` does not find the logs, which are not in the default
//!    directory.
//!
//! The first failure stops the run, and so do Ctrl-C, SIGTERM and SIGHUP. Either way ClockBound
//! is stopped, and chronyd is started again (or left as it was, with
//! `--restore-prior-chronyd-state`). Each case's daemon logs and configuration are kept in
//! `cbctl-sources/<case>/`.

mod expected;

use std::borrow::Cow;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use clap::Parser;
use serde::Deserialize;
use tokio::signal::unix::SignalKind;
use tracing::{info, warn};

use self::expected::{LoggedSource, NULL_VALUE, SnapshotLine, Table};
use crate::runtime::{
    ChronydGuard, ClockboundOptions, RuntimeArgs, clean_clockbound_environment, spawn_clockbound,
    stop_chronyd,
};

/// The daemon's log directory in every case. Deliberately not the default log directory, so a
/// missing `--log-dir` is detectable.
pub const LOG_DIRECTORY: &str = "/var/log/clockbound-test-cbctl-sources";
/// Where `cbctl sources` looks without `--log-dir`.
const DEFAULT_LOG_DIRECTORY: &str = "/var/log/clockbound";
const SOURCES_LOG_FILE_NAME: &str = "sources.log";
const CONFIGURATION_FILE_NAME: &str = "clockbound.toml";
/// Directory, relative to the working directory, that keeps a copy of each case's daemon logs.
const DIRECTORY_FOR_DAEMON_LOG_COPIES: &str = "cbctl-sources";

/// The daemon's snapshot period, written out rather than imported from the daemon.
const SNAPSHOT_PERIOD: Duration = Duration::from_mins(1);
/// Time allowed for a snapshot to land after its period has elapsed. The daemon writes on the
/// period within a fraction of a second, so this only bounds how long a missing snapshot takes to
/// fail the case.
const SNAPSHOT_SLACK: Duration = Duration::from_secs(5);
/// `cbctl sources` warns once the snapshot is older than two periods.
const STALE_AFTER: Duration =
    Duration::from_secs(SNAPSHOT_PERIOD.as_secs() * 2 + SNAPSHOT_SLACK.as_secs());
/// Time allowed for the `time.aws.com` pool to be resolved and polled on EC2, where it is only
/// added once the partition has been detected through IMDS.
const POOL_TIMEOUT: Duration = Duration::from_mins(5);
/// Interval between reads of `sources.log` while waiting.
const INTERVAL_BETWEEN_LOG_READS: Duration = Duration::from_secs(1);

/// What a case checks once its daemon runs.
#[derive(Debug, Clone, Copy)]
enum Check {
    /// Amazon Time Sync and the `time.aws.com` pool are listed, then the stale warning appears
    /// after the daemon stops.
    DefaultSources,
    /// Each configured server is listed once, polled but never answering.
    UnansweredServers,
    /// `cbctl sources` reports `sources.log` as not found.
    StreamDisabled,
}

impl Check {
    /// How long to wait for `sources.log` to hold what the check needs, or `None` when the
    /// check expects no `sources.log`.
    fn snapshot_timeout(self) -> Option<Duration> {
        match self {
            Self::DefaultSources => Some(POOL_TIMEOUT),
            Self::UnansweredServers => Some(SNAPSHOT_PERIOD * 2 + SNAPSHOT_SLACK),
            Self::StreamDisabled => None,
        }
    }

    /// Whether `snapshots` hold enough to check: two snapshots, so counters can be compared. The
    /// default sources also need a pool row, because the daemon adds the `time.aws.com` pool
    /// only once IMDS has reported the partition.
    fn has_enough_snapshots(self, snapshots: &[SnapshotLine]) -> bool {
        snapshots.len() >= 2
            && match self {
                Self::DefaultSources => snapshots
                    .last()
                    .is_some_and(|last| last.pool_sources().next().is_some()),
                Self::UnansweredServers | Self::StreamDisabled => true,
            }
    }

    /// Re-reads `sources.log` until it has enough snapshots for the check.
    ///
    /// # Errors
    ///
    /// Returns an error if `timeout` passes first, or if `sources.log` cannot be read.
    async fn wait_for_snapshots(self, timeout: Duration) -> Result<()> {
        let sources_log = Path::new(LOG_DIRECTORY).join(SOURCES_LOG_FILE_NAME);
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let snapshots = SnapshotLine::read_log(&sources_log)?;
            if self.has_enough_snapshots(&snapshots) {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                bail!(
                    "sources.log never had the snapshots {self:?} needs: gave up after \
                     {timeout:?} with {} snapshots in {}",
                    snapshots.len(),
                    sources_log.display()
                );
            }
            tokio::time::sleep(INTERVAL_BETWEEN_LOG_READS).await;
        }
    }
}

#[derive(Debug)]
struct Case {
    name: &'static str,
    /// The daemon configuration, from `test-system/assets/cbctl-sources/<name>.toml`.
    configuration: &'static str,
    check: Check,
}

impl Case {
    /// Writes the embedded configuration into the log directory, so the daemon reads it from a
    /// file and it is kept with the logs it produced.
    fn write_configuration(&self) -> Result<PathBuf> {
        fs::create_dir_all(LOG_DIRECTORY)
            .with_context(|| format!("failed to create {LOG_DIRECTORY}"))?;
        let path = Path::new(LOG_DIRECTORY).join(CONFIGURATION_FILE_NAME);
        fs::write(&path, self.configuration)
            .with_context(|| format!("failed to write {}", path.display()))?;
        info!(path = %path.display(), "daemon configuration:\n{}", self.configuration);
        Ok(path)
    }
}

/// The cases, run in this order.
const CASES: [Case; 3] = [
    Case {
        name: "default_sources_are_listed",
        configuration: include_str!("../../assets/cbctl-sources/default_sources_are_listed.toml"),
        check: Check::DefaultSources,
    },
    Case {
        name: "configured_servers_that_never_answer_are_listed",
        configuration: include_str!(
            "../../assets/cbctl-sources/configured_servers_that_never_answer_are_listed.toml"
        ),
        check: Check::UnansweredServers,
    },
    Case {
        name: "disabled_sources_stream_is_reported",
        configuration: include_str!(
            "../../assets/cbctl-sources/disabled_sources_stream_is_reported.toml"
        ),
        check: Check::StreamDisabled,
    },
];

/// The parts of a daemon configuration the checks depend on, read from the case's TOML so the
/// asset stays the only place they are written. Other keys are ignored.
#[derive(Debug, Deserialize)]
struct DaemonConfiguration {
    logging: LoggingConfiguration,
    #[serde(default)]
    sources: SourcesConfiguration,
}

#[derive(Debug, Deserialize)]
struct LoggingConfiguration {
    log_directory: String,
    sources: Option<StreamConfiguration>,
}

#[derive(Debug, Deserialize)]
struct StreamConfiguration {
    enabled: bool,
}

#[derive(Debug, Default, Deserialize)]
struct SourcesConfiguration {
    #[serde(default)]
    ntp: Vec<NtpSourceConfiguration>,
}

#[derive(Debug, Deserialize)]
struct NtpSourceConfiguration {
    server: Option<String>,
}

impl DaemonConfiguration {
    fn parse(case: &Case) -> Result<Self> {
        toml::from_str(case.configuration)
            .with_context(|| format!("the configuration of case {} is not valid TOML", case.name))
    }

    /// The `server` entries of `[[sources.ntp]]`, in order.
    fn servers(&self) -> Vec<&str> {
        self.sources
            .ntp
            .iter()
            .filter_map(|source| source.server.as_deref())
            .collect()
    }

    fn sources_stream_enabled(&self) -> bool {
        self.logging
            .sources
            .as_ref()
            .is_some_and(|stream| stream.enabled)
    }

    /// Checks that the configuration logs to [`LOG_DIRECTORY`], enables the sources stream
    /// exactly when the case's check reads `sources.log`, and adds servers only for the check
    /// that expects them.
    ///
    /// # Errors
    ///
    /// Returns an error naming the first rule the configuration breaks.
    fn check_fits(&self, case: &Case) -> Result<()> {
        ensure!(
            self.logging.log_directory == LOG_DIRECTORY,
            "case {}: log_directory is {:?}, expected {LOG_DIRECTORY:?}",
            case.name,
            self.logging.log_directory
        );
        ensure!(
            self.sources_stream_enabled() != matches!(case.check, Check::StreamDisabled),
            "case {}: the sources stream setting does not match its check",
            case.name
        );
        ensure!(
            self.servers().is_empty() != matches!(case.check, Check::UnansweredServers),
            "case {}: the configured servers do not match its check",
            case.name
        );
        Ok(())
    }
}

/// Arguments of the `cbctl-sources` subcommand.
#[derive(Debug, Parser)]
pub struct Args {
    /// Path to the `clockbound` binary.
    #[clap(long, default_value = "target/release/clockbound")]
    clockbound: PathBuf,
    /// Path to the `cbctl` binary.
    #[clap(long, default_value = "target/release/cbctl")]
    cbctl: PathBuf,
    /// Run the ClockBound daemon with `--verbose`.
    #[clap(long)]
    verbose: bool,
    #[clap(flatten)]
    runtime: RuntimeArgs,
}

/// Run the test.
///
/// # Errors
///
/// Returns an error if a check fails, if the run is interrupted by Ctrl-C, SIGTERM or SIGHUP, or
/// if chronyd, ClockBound or `cbctl` cannot be controlled. Either way, ClockBound is stopped and
/// chronyd is put back.
pub fn run(args: &Args) -> Result<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("failed to build the Tokio runtime")?
        .block_on(async {
            // Ctrl-C, SIGTERM and SIGHUP drop `run_test`, so that its guards stop ClockBound and
            // put chronyd back. `biased;` polls the signal branches first, so that they are
            // handled before `run_test` changes anything.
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
    let daemon_logs = DaemonLogs::new();
    daemon_logs.reset_copies_directory()?;
    // Dropped after every case's ClockBound guard, so chronyd starts after ClockBound has stopped.
    let chronyd = stop_chronyd(args.runtime.restore_policy())?;
    for case in &CASES {
        let configuration = DaemonConfiguration::parse(case)?;
        configuration.check_fits(case)?;
        info!(
            case = case.name,
            servers = ?configuration.servers(),
            check = ?case.check,
            "case started"
        );
        let result = run_case(args, &chronyd, case, &configuration).await;
        daemon_logs.copy_for_case(case.name);
        result.with_context(|| format!("case {} failed", case.name))?;
        info!(case = case.name, "case passed");
    }
    Ok(())
}

/// Starts a fresh daemon with the case's configuration, observes it, stops it whatever the
/// observation's outcome, then checks what was observed.
#[tracing::instrument(skip_all, fields(case = case.name))]
async fn run_case(
    args: &Args,
    chronyd: &ChronydGuard,
    case: &Case,
    configuration: &DaemonConfiguration,
) -> Result<()> {
    let log_directory = Path::new(LOG_DIRECTORY);
    // Removes shm0, shm1 and the previous case's logs.
    clean_clockbound_environment(log_directory)?;
    let configuration_path = case.write_configuration()?;
    let mut options = ClockboundOptions::new(&args.clockbound);
    options.verbose = args.verbose;
    options.configuration = Some(configuration_path);
    options
        .log_file
        .clone_from(&args.runtime.clockbound_log_file);
    let daemon = spawn_clockbound(chronyd, &options)?;
    let observed = match case.check {
        Check::StreamDisabled => Observation::collect_without_stream(&args.cbctl).await,
        Check::DefaultSources | Check::UnansweredServers => {
            Observation::collect(&args.cbctl, case.check).await
        }
    };
    // Stop the daemon before checking either result, so a failed observation still stops it.
    let shutdown = daemon.shutdown().await;
    let observation = observed?;
    shutdown?;

    match case.check {
        Check::DefaultSources => {
            observation.check_default_sources()?;
            AfterStop::collect(&args.cbctl).await?.check_stale_warning()
        }
        Check::UnansweredServers => observation.check_unanswered_servers(&configuration.servers()),
        Check::StreamDisabled => observation.check_stream_disabled(),
    }
}

/// What a case saw of its running daemon.
#[derive(Debug)]
struct Observation {
    /// Every snapshot in `sources.log`, oldest first, read after `with_log_dir` ran. Empty when
    /// the sources stream is disabled.
    snapshots: Vec<SnapshotLine>,
    /// `cbctl sources --log-dir LOG_DIRECTORY`.
    with_log_dir: CbctlOutput,
    /// `cbctl sources` without `--log-dir`, or `None` when that run would prove nothing: the
    /// stream is disabled, or this host has a `sources.log` in the default directory.
    without_log_dir: Option<CbctlOutput>,
}

impl Observation {
    /// Waits for the snapshots `check` needs, then runs `cbctl sources` with and without
    /// `--log-dir` and reads `sources.log`. All of a case's IO against its running daemon
    /// happens here.
    async fn collect(cbctl: &Path, check: Check) -> Result<Self> {
        let log_directory = Path::new(LOG_DIRECTORY);
        let timeout = check
            .snapshot_timeout()
            .with_context(|| format!("{check:?} expects no sources.log"))?;
        check.wait_for_snapshots(timeout).await?;

        let with_log_dir = CbctlOutput::run(cbctl, Some(log_directory)).await?;
        let without_log_dir = if Path::new(DEFAULT_LOG_DIRECTORY)
            .join(SOURCES_LOG_FILE_NAME)
            .exists()
        {
            warn!(
                "{DEFAULT_LOG_DIRECTORY}/{SOURCES_LOG_FILE_NAME} exists on this host, skipping \
                 the check that cbctl sources needs --log-dir"
            );
            None
        } else {
            Some(CbctlOutput::run(cbctl, None).await?)
        };
        // Read after cbctl ran, so the snapshot it rendered is in the log.
        let snapshots = SnapshotLine::read_log(&log_directory.join(SOURCES_LOG_FILE_NAME))?;
        Ok(Self {
            snapshots,
            with_log_dir,
            without_log_dir,
        })
    }

    /// Waits past the first snapshot, which would create `sources.log` if the stream were on,
    /// then runs `cbctl sources --log-dir`.
    async fn collect_without_stream(cbctl: &Path) -> Result<Self> {
        tokio::time::sleep(SNAPSHOT_PERIOD + SNAPSHOT_SLACK).await;
        Ok(Self {
            snapshots: Vec::new(),
            with_log_dir: CbctlOutput::run(cbctl, Some(Path::new(LOG_DIRECTORY))).await?,
            without_log_dir: None,
        })
    }

    /// The snapshot the table's footer names. A snapshot can land after cbctl ran, so this is
    /// not always the last one.
    fn rendered_snapshot(&self, table: &Table) -> Result<&SnapshotLine> {
        let rendered_at = table.snapshot_time()?;
        let mut matching = Vec::new();
        for snapshot in &self.snapshots {
            if snapshot.taken_at()?.timestamp() == rendered_at.timestamp() {
                matching.push(snapshot);
            }
        }
        match matching.as_slice() {
            [snapshot] => Ok(snapshot),
            _ => bail!(
                "the table renders the snapshot from {rendered_at}, which {} snapshots in \
                 sources.log match",
                matching.len()
            ),
        }
    }

    /// Applies the checks every case with a `sources.log` shares. Returns the table and the
    /// snapshot it rendered.
    fn check_common(&self) -> Result<(Table, &SnapshotLine)> {
        for snapshot in &self.snapshots {
            snapshot.check_invariants()?;
        }
        for pair in self.snapshots.windows(2) {
            pair[1].check_counters_since(&pair[0])?;
        }
        if let Some(output) = &self.without_log_dir {
            output.check_not_found("the logs are only in a non-default directory")?;
        }
        let table = self.with_log_dir.table()?;
        info!("cbctl sources reported:\n{}", self.with_log_dir.stdout());
        let snapshot = self.rendered_snapshot(&table)?;
        table.check_renders(snapshot)?;
        ensure!(
            table.stale_warning.is_none(),
            "a fresh snapshot is reported as stale"
        );
        Ok((table, snapshot))
    }

    fn check_default_sources(&self) -> Result<()> {
        let (_, snapshot) = self.check_common()?;
        let time_sync = snapshot.time_sync_source()?;
        info!(
            identifier = time_sync.identifier,
            status = time_sync.health.status,
            selected = time_sync.is_selected(),
            responses = time_sync.stats.responses,
            requests = time_sync.stats.requests,
            "Amazon Time Sync row"
        );
        ensure!(
            time_sync.health.status == "SYNCHRONIZED" && time_sync.stats.responses > 0,
            "Amazon Time Sync is not answering: {time_sync:?}"
        );
        let pool_rows: Vec<&LoggedSource> = snapshot.pool_sources().collect();
        info!(
            pool_rows = pool_rows.len(),
            identifiers = ?pool_rows.iter().map(|row| &row.identifier).collect::<Vec<_>>(),
            "time.aws.com pool rows"
        );
        ensure!(
            (1..=5).contains(&pool_rows.len()),
            "expected 1 to 5 time.aws.com pool rows, found {}: {pool_rows:?}",
            pool_rows.len()
        );
        snapshot.check_one_selected()
    }

    fn check_unanswered_servers(&self, servers: &[&str]) -> Result<()> {
        let (table, snapshot) = self.check_common()?;
        let first = &self.snapshots[0];
        for server in servers {
            let identifier = format!("{server}:123");
            let rows: Vec<&LoggedSource> = snapshot
                .ntp_sources()
                .filter(|source| source.identifier == identifier)
                .collect();
            let [row] = rows.as_slice() else {
                bail!(
                    "expected exactly one row for configured server {identifier}, found {}",
                    rows.len()
                );
            };
            let latency = table.row(&identifier).map(|r| r.latency.as_str());
            info!(
                identifier,
                status = row.health.status,
                never_selected = row.never_selected(),
                responses = row.stats.responses,
                requests = row.stats.requests,
                latency,
                "configured server row"
            );
            ensure!(
                row.health.status == "UNKNOWN"
                    && row.stats.responses == 0
                    && row.never_selected()
                    && latency == Some(NULL_VALUE),
                "{identifier} should be polled but never answer: {row:?}"
            );
            snapshot.check_requests_grew_since(first, &identifier)?;
        }
        let time_sync = snapshot.time_sync_source()?;
        info!(
            identifier = time_sync.identifier,
            status = time_sync.health.status,
            selected = time_sync.is_selected(),
            "Amazon Time Sync row alongside the configured servers"
        );
        ensure!(
            time_sync.health.status == "SYNCHRONIZED",
            "Amazon Time Sync is not answering alongside the configured servers: {time_sync:?}"
        );
        snapshot.check_one_selected()
    }

    fn check_stream_disabled(&self) -> Result<()> {
        self.with_log_dir
            .check_not_found("the sources stream is disabled")
    }
}

/// What `cbctl sources` reports once the daemon has stopped and its last snapshot is stale.
#[derive(Debug)]
struct AfterStop {
    output: CbctlOutput,
    /// Age of the last snapshot when `output` was taken.
    snapshot_age: Duration,
}

impl AfterStop {
    /// Waits until the last snapshot is stale, then runs `cbctl sources`.
    async fn collect(cbctl: &Path) -> Result<Self> {
        info!("checking the stale snapshot warning after the daemon stopped");
        let log_directory = Path::new(LOG_DIRECTORY);
        let last = SnapshotLine::read_log(&log_directory.join(SOURCES_LOG_FILE_NAME))?
            .pop()
            .context("sources.log is empty")?;
        if let Some(remaining) = STALE_AFTER.checked_sub(last.age()?) {
            tokio::time::sleep(remaining).await;
        }
        let output = CbctlOutput::run(cbctl, Some(log_directory)).await?;
        Ok(Self {
            output,
            snapshot_age: last.age()?,
        })
    }

    /// `cbctl sources` must warn that the last snapshot is stale.
    fn check_stale_warning(&self) -> Result<()> {
        let table = self.output.table()?;
        info!(
            snapshot_age = ?self.snapshot_age,
            stale_after = ?STALE_AFTER,
            stale_warning = table.stale_warning.as_deref(),
            "cbctl sources after the daemon stopped"
        );
        ensure!(
            table.stale_warning.is_some(),
            "no stale warning {:?} after the last snapshot:\n{}",
            self.snapshot_age,
            self.output.stdout()
        );
        Ok(())
    }
}

/// The output of one `cbctl sources` run.
#[derive(Debug)]
struct CbctlOutput(Output);

impl CbctlOutput {
    async fn run(cbctl: &Path, log_dir: Option<&Path>) -> Result<Self> {
        let mut command = tokio::process::Command::new(cbctl);
        command.arg("sources");
        if let Some(log_dir) = log_dir {
            command.arg("--log-dir").arg(log_dir);
        }
        command
            .output()
            .await
            .map(Self)
            .with_context(|| format!("failed to run {} sources", cbctl.display()))
    }

    fn stdout(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(&self.0.stdout)
    }

    /// The table of a successful run.
    fn table(&self) -> Result<Table> {
        ensure!(
            self.0.status.success() && self.0.stderr.is_empty(),
            "cbctl sources {}",
            self.describe()
        );
        let stdout = std::str::from_utf8(&self.0.stdout).context("non UTF-8 output")?;
        Table::try_from(stdout)
    }

    /// `cbctl sources` must report `sources.log` as not found, for the reason `why`.
    fn check_not_found(&self, why: &str) -> Result<()> {
        let stderr = String::from_utf8_lossy(&self.0.stderr);
        info!(
            exit_code = self.0.status.code(),
            stderr = stderr.lines().next().unwrap_or_default(),
            why,
            "cbctl sources without a sources.log"
        );
        ensure!(
            self.0.status.code() == Some(1)
                && self.0.stdout.is_empty()
                && stderr.starts_with("error: unable to find sources.log in "),
            "cbctl sources should report sources.log as not found when {why}, but {}",
            self.describe()
        );
        Ok(())
    }

    fn describe(&self) -> String {
        format!(
            "exited with {}, stdout {:?} and stderr {:?}",
            self.0.status,
            self.stdout(),
            String::from_utf8_lossy(&self.0.stderr)
        )
    }
}

// TODO: share one `DaemonLogs` with the system-clock test, which has the same two methods, from
// `runtime.rs` in a follow-up.
/// The daemon's log files, and the copies the test keeps of them.
struct DaemonLogs {
    /// The daemon's log directory, [`LOG_DIRECTORY`].
    log_directory: PathBuf,
    /// The directory that keeps a copy of each case's daemon logs, in `<case>/`.
    copies_directory: PathBuf,
}

impl DaemonLogs {
    fn new() -> Self {
        Self {
            log_directory: PathBuf::from(LOG_DIRECTORY),
            copies_directory: PathBuf::from(DIRECTORY_FOR_DAEMON_LOG_COPIES),
        }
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

    /// Copies the daemon's log files and configuration into `<case_name>/` under the copies
    /// directory, for CI to keep. The next case's cleanup deletes the originals. Best effort,
    /// since the logs are evidence, not part of the check.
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
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    use super::expected::HEADERS;
    use super::*;

    /// Every embedded configuration parses and fits its case, so a broken asset fails here
    /// rather than on a runner.
    #[test]
    fn configurations_fit_their_checks() {
        for case in &CASES {
            DaemonConfiguration::parse(case)
                .and_then(|configuration| configuration.check_fits(case))
                .unwrap();
        }
    }

    #[test]
    fn configured_servers_are_read_from_the_asset() {
        let case = CASES
            .iter()
            .find(|case| matches!(case.check, Check::UnansweredServers))
            .unwrap();
        let configuration = DaemonConfiguration::parse(case).unwrap();
        assert_eq!(configuration.servers(), ["192.0.2.1", "192.0.2.2"]);
    }

    /// An NTP source as `(identifier, status, selected, responses, requests)`.
    type Source = (&'static str, &'static str, bool, u64, u64);

    const TIME_SYNC: &str = "169.254.169.123:123";
    const POOL: &str = "198.51.100.7:123";
    const SERVERS: [&str; 2] = ["192.0.2.1", "192.0.2.2"];

    const DEFAULT_EARLIER: &[Source] = &[
        (TIME_SYNC, "SYNCHRONIZED", true, 10, 10),
        (POOL, "SYNCHRONIZED", false, 1, 1),
    ];
    const DEFAULT_LATER: &[Source] = &[
        (TIME_SYNC, "SYNCHRONIZED", true, 40, 40),
        (POOL, "SYNCHRONIZED", false, 4, 4),
    ];
    const UNANSWERED_EARLIER: &[Source] = &[
        (TIME_SYNC, "SYNCHRONIZED", true, 10, 10),
        ("192.0.2.1:123", "UNKNOWN", false, 0, 1),
        ("192.0.2.2:123", "UNKNOWN", false, 0, 1),
    ];
    const UNANSWERED_LATER: &[Source] = &[
        (TIME_SYNC, "SYNCHRONIZED", true, 40, 40),
        ("192.0.2.1:123", "UNKNOWN", false, 0, 3),
        ("192.0.2.2:123", "UNKNOWN", false, 0, 3),
    ];

    const EARLIER_AT: &str = "2026-07-16T14:33:00Z";
    const LATER_AT: &str = "2026-07-16T14:34:00Z";

    fn snapshot(sources: &[Source]) -> SnapshotLine {
        snapshot_at(LATER_AT, sources)
    }

    fn snapshot_at(at: &str, sources: &[Source]) -> SnapshotLine {
        let sources: Vec<String> = sources
            .iter()
            .map(|&(identifier, status, selected, responses, requests)| {
                let selected_at = if selected {
                    r#""2026-07-16T13:22:01Z""#
                } else {
                    "null"
                };
                let summary = if responses > 0 {
                    r#"{"min":1,"median":1,"max":1}"#
                } else {
                    "null"
                };
                format!(
                    r#"{{"type":"ntp","identifier":"{identifier}","health":{{"selected_at":{selected_at},"deselected_at":null,"status":"{status}"}},"stats":{{"requests":{requests},"responses":{responses},"latency_ns":{summary},"source_clock_error_bound_ns":{summary}}}}}"#
                )
            })
            .collect();
        let line = format!(
            r#"{{"timestamp":"{at}","event":"sources_snapshot","sources_snapshot":{{"sources":[{}]}}}}"#,
            sources.join(","),
        );
        SnapshotLine::parse_log(&line).unwrap().remove(0)
    }

    fn table(sources: &[Source], stale: bool) -> CbctlOutput {
        table_at(LATER_AT, sources, stale)
    }

    fn table_at(at: &str, sources: &[Source], stale: bool) -> CbctlOutput {
        let mut text = HEADERS.join("  ") + "\n";
        for &(identifier, status, selected, responses, requests) in sources {
            let selected = if selected { "selected" } else { "never" };
            let value = if responses > 0 { "141 us" } else { NULL_VALUE };
            text += &format!(
                "{identifier}  ntp  {status}  {selected}  {value}  {value}  2s  {responses}/{requests}\n"
            );
        }
        text += &format!("\n[ Snapshot from {at} (21s ago) ]\n");
        if stale {
            text += "[ WARNING: snapshot is 3m old; clockbound daemon appears to have stopped logging ]\n";
        }
        output(0, text.into_bytes(), "")
    }

    fn output(code: i32, stdout: Vec<u8>, stderr: &str) -> CbctlOutput {
        CbctlOutput(Output {
            status: ExitStatus::from_raw(code << 8),
            stdout,
            stderr: stderr.into(),
        })
    }

    fn not_found() -> CbctlOutput {
        output(
            1,
            Vec::new(),
            "error: unable to find sources.log in /var/log/clockbound\n",
        )
    }

    /// Two snapshots, with `cbctl sources` rendering the later one and not finding the logs
    /// without `--log-dir`.
    fn observed(earlier: &[Source], later: &[Source]) -> Observation {
        Observation {
            snapshots: vec![snapshot_at(EARLIER_AT, earlier), snapshot(later)],
            with_log_dir: table(later, false),
            without_log_dir: Some(not_found()),
        }
    }

    fn error(result: Result<()>) -> String {
        format!("{:#}", result.unwrap_err())
    }

    #[test]
    fn daemon_logs_are_copied_per_case_and_reset() {
        let logs = tempfile::tempdir().unwrap();
        let copies = tempfile::tempdir().unwrap();
        fs::write(logs.path().join(SOURCES_LOG_FILE_NAME), "snapshot\n").unwrap();
        fs::create_dir(logs.path().join("subdirectory")).unwrap();
        let daemon_logs = DaemonLogs {
            log_directory: logs.path().to_path_buf(),
            copies_directory: copies.path().join("copies"),
        };

        daemon_logs.copy_for_case("a_case");
        let case_copies = daemon_logs.copies_directory.join("a_case");
        assert_eq!(
            fs::read_to_string(case_copies.join(SOURCES_LOG_FILE_NAME)).unwrap(),
            "snapshot\n"
        );
        assert!(!case_copies.join("subdirectory").exists());

        daemon_logs.reset_copies_directory().unwrap();
        assert!(!daemon_logs.copies_directory.exists());
        // Resetting again, with nothing to remove, still succeeds.
        daemon_logs.reset_copies_directory().unwrap();
    }

    #[test]
    fn two_snapshots_are_enough_for_unanswered_servers() {
        let check = Check::UnansweredServers;
        assert!(!check.has_enough_snapshots(&[snapshot(UNANSWERED_EARLIER)]));
        assert!(
            check.has_enough_snapshots(&[snapshot(UNANSWERED_EARLIER), snapshot(UNANSWERED_LATER)])
        );
    }

    #[test]
    fn default_sources_also_wait_for_a_pool_row() {
        let check = Check::DefaultSources;
        let without_pool = [
            snapshot(&DEFAULT_EARLIER[..1]),
            snapshot(&DEFAULT_LATER[..1]),
        ];
        assert!(!check.has_enough_snapshots(&without_pool));
        let with_pool = [snapshot(&DEFAULT_EARLIER[..1]), snapshot(DEFAULT_LATER)];
        assert!(check.has_enough_snapshots(&with_pool));
    }

    #[test]
    fn common_checks_use_the_snapshot_the_footer_names() {
        let mut observation = observed(DEFAULT_EARLIER, DEFAULT_LATER);
        // A snapshot that landed after cbctl ran.
        observation
            .snapshots
            .push(snapshot_at("2026-07-16T14:35:00Z", DEFAULT_LATER));
        observation.check_default_sources().unwrap();
    }

    #[test]
    fn common_checks_fail_when_no_snapshot_has_the_footer_time() {
        let mut observation = observed(DEFAULT_EARLIER, DEFAULT_LATER);
        observation.with_log_dir = table_at("2026-07-16T14:36:00Z", DEFAULT_LATER, false);
        let error = error(observation.check_default_sources());
        assert!(error.contains("which 0 snapshots"), "{error}");
    }

    #[test]
    fn default_sources_pass() {
        observed(DEFAULT_EARLIER, DEFAULT_LATER)
            .check_default_sources()
            .unwrap();
    }

    #[test]
    fn default_sources_fail_without_a_pool_row() {
        let observation = observed(&DEFAULT_EARLIER[..1], &DEFAULT_LATER[..1]);
        let error = error(observation.check_default_sources());
        assert!(error.contains("time.aws.com pool rows"), "{error}");
    }

    #[test]
    fn common_checks_fail_when_cbctl_finds_logs_without_log_dir() {
        let mut observation = observed(DEFAULT_EARLIER, DEFAULT_LATER);
        observation.without_log_dir = Some(table(DEFAULT_LATER, false));
        let error = error(observation.check_default_sources());
        assert!(error.contains("non-default directory"), "{error}");
    }

    #[test]
    fn common_checks_fail_when_the_table_renders_another_snapshot() {
        let mut observation = observed(DEFAULT_EARLIER, DEFAULT_LATER);
        observation.with_log_dir = table(DEFAULT_EARLIER, false);
        let error = error(observation.check_default_sources());
        assert!(error.contains("do not match sources.log"), "{error}");
    }

    #[test]
    fn common_checks_fail_on_a_stale_warning_while_running() {
        let mut observation = observed(DEFAULT_EARLIER, DEFAULT_LATER);
        observation.with_log_dir = table(DEFAULT_LATER, true);
        let error = error(observation.check_default_sources());
        assert!(error.contains("reported as stale"), "{error}");
    }

    #[test]
    fn unanswered_servers_pass() {
        observed(UNANSWERED_EARLIER, UNANSWERED_LATER)
            .check_unanswered_servers(&SERVERS)
            .unwrap();
    }

    #[test]
    fn unanswered_servers_fail_when_requests_do_not_grow() {
        let observation = observed(UNANSWERED_EARLIER, UNANSWERED_EARLIER);
        let error = error(observation.check_unanswered_servers(&SERVERS));
        assert!(error.contains("did not grow"), "{error}");
    }

    #[test]
    fn unanswered_servers_fail_when_a_server_answers() {
        let later: &[Source] = &[
            (TIME_SYNC, "SYNCHRONIZED", true, 40, 40),
            ("192.0.2.1:123", "UNKNOWN", false, 1, 3),
            ("192.0.2.2:123", "UNKNOWN", false, 0, 3),
        ];
        let observation = observed(UNANSWERED_EARLIER, later);
        let error = error(observation.check_unanswered_servers(&SERVERS));
        assert!(error.contains("polled but never answer"), "{error}");
    }

    #[test]
    fn unanswered_servers_fail_when_a_server_is_missing() {
        let observation = observed(UNANSWERED_EARLIER, UNANSWERED_LATER);
        let error = error(observation.check_unanswered_servers(&["192.0.2.3"]));
        assert!(error.contains("found 0"), "{error}");
    }

    #[test]
    fn stream_disabled_passes_when_sources_log_is_not_found() {
        let observation = Observation {
            snapshots: Vec::new(),
            with_log_dir: not_found(),
            without_log_dir: None,
        };
        observation.check_stream_disabled().unwrap();
    }

    #[test]
    fn stream_disabled_fails_when_a_table_is_printed() {
        let observation = Observation {
            snapshots: Vec::new(),
            with_log_dir: table(DEFAULT_LATER, false),
            without_log_dir: None,
        };
        let error = error(observation.check_stream_disabled());
        assert!(error.contains("not found"), "{error}");
    }

    #[test]
    fn stale_warning_passes_when_reported() {
        let after_stop = AfterStop {
            output: table(DEFAULT_LATER, true),
            snapshot_age: STALE_AFTER,
        };
        after_stop.check_stale_warning().unwrap();
    }

    #[test]
    fn stale_warning_fails_when_missing() {
        let after_stop = AfterStop {
            output: table(DEFAULT_LATER, false),
            snapshot_age: STALE_AFTER,
        };
        let error = error(after_stop.check_stale_warning());
        assert!(error.contains("no stale warning"), "{error}");
    }
}
