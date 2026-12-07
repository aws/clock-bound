//! Sources log entry types and emit helpers.
//!
//! The sources log (`sources.log`) emits periodic snapshots describing every time source known
//! to the daemon, selected or not. It records each source's identity, selection history, health,
//! and sample statistics, and backs the `cbctl sources` command.
//!
//! ## Usage
//!
//! ```ignore
//! use crate::daemon::logging::sources::log_sources_snapshot;
//!
//! log_sources_snapshot(&sources);
//! ```

use serde::{Deserialize, Serialize};

use super::{LogEvent, SourceType, StructuredLog, emit_event, format_log_instant};
use crate::daemon::clock_sync_algorithm::ff::{SkmSummary, StatSummary};
use crate::daemon::clock_sync_algorithm::{SourceInfo, Tenure};
use crate::daemon::time::Duration;

/// How often the daemon emits a snapshot to `sources.log`.
pub const SNAPSHOT_PERIOD_SECS: u64 = 60;

/// The window over which per-source sample statistics are computed and reported.
///
/// Clamped to the sample buffer's own window if larger (see
/// [`skm_summary_of`](crate::daemon::clock_sync_algorithm::ff)).
pub const STATS_WINDOW: Duration = Duration::from_minutes(10);

/// What the clock sync algorithm knows about a source.
#[derive(Debug, Clone)]
pub struct SourceAlgoData {
    pub source_info: SourceInfo,
    pub poll_interval: Duration,
    /// The source's most recent selection tenure, or `None` if it has never been selected.
    pub tenure: Option<Tenure>,
    pub skm: SkmSummary,
}

/// What the IO task serving a source knows about it.
#[derive(Debug, Clone, Copy)]
pub struct SourceIoData {
    pub requests: u64,
    pub responses: u64,
    pub status: SourceStatus,
}

/// Everything the sources log reports about one source.
#[derive(Debug, Clone)]
pub struct SourceData {
    algo: SourceAlgoData,
    io: SourceIoData,
}

impl SourceData {
    pub fn new(algo: SourceAlgoData, io: SourceIoData) -> Self {
        Self { algo, io }
    }

    /// Test-only: the source this data describes.
    #[cfg(test)]
    pub(crate) fn source_info(&self) -> &SourceInfo {
        &self.algo.source_info
    }
}

/// What the daemon can tell about a source's current state from how it has been answering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SourceStatus {
    /// The source has no recent response, or the response is not enough to tell.
    Unknown,
    /// The source has recently answered that it is synchronized.
    Synchronized,
    /// The source has recently answered that it is unsynchronized.
    FreeRunning,
}

/// Body of a `sources_snapshot` event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct SourcesSnapshot {
    sources: Vec<SourceRow>,
}

#[cfg(feature = "daemon")]
impl SourcesSnapshot {
    /// Consume the snapshot, returning one row per source.
    pub fn into_sources(self) -> Vec<SourceRow> {
        self.sources
    }
}

impl LogEvent for SourcesSnapshot {
    const STREAM: StructuredLog = StructuredLog::Sources;
    const EVENT: &'static str = "sources_snapshot";
}

impl From<&[SourceData]> for SourcesSnapshot {
    fn from(sources: &[SourceData]) -> Self {
        Self {
            sources: sources.iter().map(SourceRow::from).collect(),
        }
    }
}

/// One source's full state within a snapshot.
///
/// Every field is always present; absent data is `null` within a field, never a
/// missing key, so all rows share one schema regardless of warm-up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct SourceRow {
    #[serde(rename = "type")]
    source_type: SourceType,
    /// Address (`ip:port`) or device path (`/dev/ptp0`).
    identifier: String,
    /// Configured poll interval, in seconds.
    poll_interval_sec: f64,
    health: Health,
    stats: Stats,
}

#[cfg(feature = "daemon")]
impl SourceRow {
    /// Synchronization protocol of the source.
    pub fn source_type(&self) -> SourceType {
        self.source_type
    }

    /// Address (`ip:port`) or device path (`/dev/ptp0`).
    pub fn identifier(&self) -> &str {
        &self.identifier
    }

    /// Configured poll interval, in seconds.
    pub fn poll_interval_sec(&self) -> f64 {
        self.poll_interval_sec
    }

    /// Selection history and current responsiveness.
    pub fn health(&self) -> &Health {
        &self.health
    }

    /// Aggregates computed over the source's sample buffer.
    pub fn stats(&self) -> &Stats {
        &self.stats
    }
}

impl From<&SourceData> for SourceRow {
    fn from(data: &SourceData) -> Self {
        let SourceData { algo, io } = data;
        Self {
            source_type: SourceType::from(&algo.source_info),
            identifier: algo.source_info.identifier(),
            poll_interval_sec: algo.poll_interval.as_seconds_f64(),
            health: Health {
                selected_at: algo
                    .tenure
                    .map(|tenure| format_log_instant(tenure.selected_at)),
                deselected_at: algo
                    .tenure
                    .and_then(|tenure| tenure.deselected_at)
                    .map(format_log_instant),
                status: io.status,
            },
            stats: Stats::new(&algo.skm, io),
        }
    }
}

/// A source's selection history and current responsiveness.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Health {
    /// When the source began its current (or most recent) selection tenure, or
    /// `None` if never selected.
    selected_at: Option<String>,
    /// When the source's last selection tenure ended, or `None` if currently
    /// selected or never selected.
    deselected_at: Option<String>,
    status: SourceStatus,
}

#[cfg(feature = "daemon")]
impl Health {
    /// When the source began its current (or most recent) selection tenure, or `None` if never
    /// selected.
    pub fn selected_at(&self) -> Option<&str> {
        self.selected_at.as_deref()
    }

    /// When the source's last selection tenure ended, or `None` if currently selected or never
    /// selected.
    pub fn deselected_at(&self) -> Option<&str> {
        self.deselected_at.as_deref()
    }

    /// Current responsiveness of the source.
    pub fn status(&self) -> SourceStatus {
        self.status
    }
}

/// A min/median/max summary for log output, in nanoseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StatSummaryNs {
    min: i64,
    median: i64,
    max: i64,
}

#[cfg(feature = "daemon")]
impl StatSummaryNs {
    /// The median, in nanoseconds.
    pub fn median(&self) -> i64 {
        self.median
    }
}

impl From<StatSummary<Duration>> for StatSummaryNs {
    fn from(summary: StatSummary<Duration>) -> Self {
        Self {
            min: summary.min.as_nanos(),
            median: summary.median.as_nanos(),
            max: summary.max.as_nanos(),
        }
    }
}

/// Aggregates computed over a source's sample buffer at snapshot time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Stats {
    requests: u64,
    responses: u64,
    /// Measurement latency distribution over the window, or `None` if empty or
    /// no period is available to scale it.
    latency_ns: Option<StatSummaryNs>,
    /// Source-reported error bound distribution over the window, or `None` if
    /// empty.
    source_clock_error_bound_ns: Option<StatSummaryNs>,
    /// Duration the stats window spans, in seconds.
    window_duration_sec: u64,
}

impl Stats {
    fn new(skm: &SkmSummary, io: &SourceIoData) -> Self {
        Self {
            requests: io.requests,
            responses: io.responses,
            latency_ns: skm.latency.map(StatSummaryNs::from),
            source_clock_error_bound_ns: skm.source_clock_error_bound.map(StatSummaryNs::from),
            window_duration_sec: skm.window.as_seconds().unsigned_abs(),
        }
    }
}

#[cfg(feature = "daemon")]
impl Stats {
    /// Number of requests sent to the source.
    pub fn requests(&self) -> u64 {
        self.requests
    }

    /// Number of responses received from the source.
    pub fn responses(&self) -> u64 {
        self.responses
    }

    /// Measurement latency distribution over the window, or `None` if empty or no period is
    /// available to scale it.
    pub fn latency_ns(&self) -> Option<&StatSummaryNs> {
        self.latency_ns.as_ref()
    }

    /// Source-reported error bound distribution over the window, or `None` if empty.
    pub fn source_clock_error_bound_ns(&self) -> Option<&StatSummaryNs> {
        self.source_clock_error_bound_ns.as_ref()
    }
}

/// Log a sources snapshot to the sources log.
pub fn log_sources_snapshot(sources: &[SourceData]) {
    emit_event(&SourcesSnapshot::from(sources));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::clock_sync_algorithm::SourceInfo;
    use crate::daemon::logging::{
        StructuredLog,
        test_support::{assert_matches_expected, with_layer},
    };
    use crate::daemon::time::{Duration, Instant};
    use indoc::indoc;

    const TEST_VERSION: &str = "0.1.0-test";

    const NO_IO: SourceIoData = SourceIoData {
        requests: 0,
        responses: 0,
        status: SourceStatus::Unknown,
    };

    #[test]
    fn log_empty_sources_snapshot_schema() {
        let (output, _tmp) = with_layer(StructuredLog::Sources, TEST_VERSION, || {
            log_sources_snapshot(&[]);
        });

        assert_matches_expected(
            output.lines().next().unwrap(),
            indoc! {r#"
            {
                "timestamp": "",
                "event": "sources_snapshot",
                "sources_snapshot": {
                    "sources": []
                },
                "version": "0.1.0-test"
            }
            "#},
        );
    }

    #[test]
    fn log_sources_snapshot_identity_schema() {
        let data = [
            SourceData::new(
                SourceAlgoData {
                    source_info: SourceInfo::NtpSource("169.254.169.123:123".parse().unwrap()),
                    poll_interval: Duration::from_secs(16),
                    tenure: None,
                    skm: SkmSummary::default(),
                },
                NO_IO,
            ),
            SourceData::new(
                SourceAlgoData {
                    source_info: SourceInfo::Phc("/dev/ptp0".into()),
                    poll_interval: Duration::from_millis(500),
                    tenure: None,
                    skm: SkmSummary::default(),
                },
                NO_IO,
            ),
        ];

        let (output, _tmp) = with_layer(StructuredLog::Sources, TEST_VERSION, || {
            log_sources_snapshot(&data);
        });

        assert_matches_expected(
            output.lines().next().unwrap(),
            indoc! {r#"
            {
                "timestamp": "",
                "event": "sources_snapshot",
                "sources_snapshot": {
                    "sources": [
                        {
                            "type": "ntp",
                            "identifier": "169.254.169.123:123",
                            "poll_interval_sec": 16.0,
                            "health": {
                                "selected_at": null,
                                "deselected_at": null,
                                "status": "UNKNOWN"
                            },
                            "stats": {
                                "requests": 0,
                                "responses": 0,
                                "latency_ns": null,
                                "source_clock_error_bound_ns": null,
                                "window_duration_sec": 0
                            }
                        },
                        {
                            "type": "phc",
                            "identifier": "/dev/ptp0",
                            "poll_interval_sec": 0.5,
                            "health": {
                                "selected_at": null,
                                "deselected_at": null,
                                "status": "UNKNOWN"
                            },
                            "stats": {
                                "requests": 0,
                                "responses": 0,
                                "latency_ns": null,
                                "source_clock_error_bound_ns": null,
                                "window_duration_sec": 0
                            }
                        }
                    ]
                },
                "version": "0.1.0-test"
            }
            "#},
        );
    }

    #[test]
    fn log_sources_snapshot_stats_schema() {
        let data = [SourceData::new(
            SourceAlgoData {
                source_info: SourceInfo::NtpSource("169.254.169.123:123".parse().unwrap()),
                poll_interval: Duration::from_secs(16),
                tenure: None,
                skm: SkmSummary {
                    window: Duration::from_secs(1024),
                    latency: Some(StatSummary {
                        min: Duration::from_nanos(128_400),
                        median: Duration::from_nanos(141_200),
                        max: Duration::from_nanos(155_000),
                    }),
                    source_clock_error_bound: Some(StatSummary {
                        min: Duration::from_nanos(27_800),
                        median: Duration::from_nanos(30_100),
                        max: Duration::from_nanos(31_200),
                    }),
                },
            },
            SourceIoData {
                requests: 12,
                responses: 11,
                status: SourceStatus::Unknown,
            },
        )];

        let (output, _tmp) = with_layer(StructuredLog::Sources, TEST_VERSION, || {
            log_sources_snapshot(&data);
        });

        assert_matches_expected(
            output.lines().next().unwrap(),
            indoc! {r#"
            {
                "timestamp": "",
                "event": "sources_snapshot",
                "sources_snapshot": {
                    "sources": [
                        {
                            "type": "ntp",
                            "identifier": "169.254.169.123:123",
                            "poll_interval_sec": 16.0,
                            "health": {
                                "selected_at": null,
                                "deselected_at": null,
                                "status": "UNKNOWN"
                            },
                            "stats": {
                                "requests": 12,
                                "responses": 11,
                                "latency_ns": { "min": 128400, "median": 141200, "max": 155000 },
                                "source_clock_error_bound_ns": { "min": 27800, "median": 30100, "max": 31200 },
                                "window_duration_sec": 1024
                            }
                        }
                    ]
                },
                "version": "0.1.0-test"
            }
            "#},
        );
    }

    #[test]
    fn log_sources_snapshot_health_tenure_schema() {
        let ntp = |addr: &str, tenure| {
            SourceData::new(
                SourceAlgoData {
                    source_info: SourceInfo::NtpSource(addr.parse().unwrap()),
                    poll_interval: Duration::from_secs(16),
                    tenure,
                    skm: SkmSummary::default(),
                },
                NO_IO,
            )
        };
        let data = [
            // Currently selected: started, not ended.
            ntp(
                "192.0.2.1:123",
                Some(Tenure {
                    selected_at: Instant::from_secs(86_400),
                    deselected_at: None,
                }),
            ),
            // Displaced: both ends present.
            ntp(
                "192.0.2.2:123",
                Some(Tenure {
                    selected_at: Instant::from_secs(86_400),
                    deselected_at: Some(Instant::from_secs(86_460)),
                }),
            ),
            // Never selected.
            ntp("192.0.2.3:123", None),
        ];

        let (output, _tmp) = with_layer(StructuredLog::Sources, TEST_VERSION, || {
            log_sources_snapshot(&data);
        });

        assert_matches_expected(
            output.lines().next().unwrap(),
            indoc! {r#"
            {
                "timestamp": "",
                "event": "sources_snapshot",
                "sources_snapshot": {
                    "sources": [
                        {
                            "type": "ntp",
                            "identifier": "192.0.2.1:123",
                            "poll_interval_sec": 16.0,
                            "health": {
                                "selected_at": "1970-01-02T00:00:00.000000Z",
                                "deselected_at": null,
                                "status": "UNKNOWN"
                            },
                            "stats": {
                                "requests": 0,
                                "responses": 0,
                                "latency_ns": null,
                                "source_clock_error_bound_ns": null,
                                "window_duration_sec": 0
                            }
                        },
                        {
                            "type": "ntp",
                            "identifier": "192.0.2.2:123",
                            "poll_interval_sec": 16.0,
                            "health": {
                                "selected_at": "1970-01-02T00:00:00.000000Z",
                                "deselected_at": "1970-01-02T00:01:00.000000Z",
                                "status": "UNKNOWN"
                            },
                            "stats": {
                                "requests": 0,
                                "responses": 0,
                                "latency_ns": null,
                                "source_clock_error_bound_ns": null,
                                "window_duration_sec": 0
                            }
                        },
                        {
                            "type": "ntp",
                            "identifier": "192.0.2.3:123",
                            "poll_interval_sec": 16.0,
                            "health": {
                                "selected_at": null,
                                "deselected_at": null,
                                "status": "UNKNOWN"
                            },
                            "stats": {
                                "requests": 0,
                                "responses": 0,
                                "latency_ns": null,
                                "source_clock_error_bound_ns": null,
                                "window_duration_sec": 0
                            }
                        }
                    ]
                },
                "version": "0.1.0-test"
            }
            "#},
        );
    }

    #[test]
    fn emit_is_noop_without_tracing_layer() {
        use tempfile::TempDir;

        let tmp_dir = TempDir::new().unwrap();
        let log_path = tmp_dir.path().join(StructuredLog::Sources.file_name());

        log_sources_snapshot(&[]);

        assert!(
            !log_path.exists(),
            "log file should not be created when no tracing layer is registered"
        );
    }
}
