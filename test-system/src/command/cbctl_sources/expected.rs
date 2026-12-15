//! What `sources.log` and `cbctl sources` output are expected to look like.
//!
//! Both are parsed here from their documented shape, without the daemon's types, so a change to
//! either format that a customer would notice fails the test.

use std::fs;
use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{Context, Error, Result, bail, ensure};
use chrono::{DateTime, Utc};
use regex::Regex;
use serde::Deserialize;
use tracing::{info, warn};

/// Amazon Time Sync's IPv4 and IPv6 identifiers.
pub const AMAZON_TIME_SYNC: [&str; 2] = ["169.254.169.123:123", "[fd00:ec2::123]:123"];

/// The column headers of the `cbctl sources` table, in order.
pub const HEADERS: [&str; 8] = [
    "SOURCE",
    "TYPE",
    "STATUS",
    "SELECTED",
    "LATENCY",
    "SOURCE_CLOCK_ERROR_BOUND",
    "POLL",
    "RESPONSES/REQUESTS",
];

/// Rendering of an absent value in the table.
pub const NULL_VALUE: &str = "—";

/// The statuses `sources.log` may report for a source.
const STATUSES: [&str; 3] = ["UNKNOWN", "SYNCHRONIZED", "FREE_RUNNING"];

/// One line of `sources.log`.
#[derive(Debug, Clone, Deserialize)]
pub struct SnapshotLine {
    pub timestamp: String,
    pub event: String,
    pub sources_snapshot: SourcesSnapshot,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SourcesSnapshot {
    pub sources: Vec<LoggedSource>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LoggedSource {
    #[serde(rename = "type")]
    pub source_type: String,
    pub identifier: String,
    pub health: Health,
    pub stats: Stats,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Health {
    pub selected_at: Option<String>,
    pub deselected_at: Option<String>,
    pub status: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Stats {
    pub requests: u64,
    pub responses: u64,
    pub latency_ns: Option<Summary>,
    pub source_clock_error_bound_ns: Option<Summary>,
}

/// A min/median/max summary. Only whether it is present is checked: its values are rendered in
/// units that depend on their magnitude, and their formatting has unit tests in `cbctl`.
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Summary {}

impl LoggedSource {
    /// Currently selected: a tenure has started and has not ended.
    pub fn is_selected(&self) -> bool {
        self.health.selected_at.is_some() && self.health.deselected_at.is_none()
    }

    pub fn never_selected(&self) -> bool {
        self.health.selected_at.is_none() && self.health.deselected_at.is_none()
    }
}

/// A table row renders a logged source when every cell whose rendering does not depend on the
/// current time or on unit formatting agrees with the log.
impl PartialEq<TableRow> for LoggedSource {
    fn eq(&self, row: &TableRow) -> bool {
        let selected = if self.is_selected() {
            row.selected == "selected"
        } else if self.never_selected() {
            row.selected == "never"
        } else {
            row.selected.ends_with(" ago")
        };
        let latency = self.stats.latency_ns.is_some() || row.latency == NULL_VALUE;
        let bound = self.stats.source_clock_error_bound_ns.is_some()
            || row.source_clock_error_bound == NULL_VALUE;
        self.identifier == row.source
            && self.source_type == row.source_type
            && self.health.status == row.status
            && self.stats.responses == row.responses
            && self.stats.requests == row.requests
            && selected
            && latency
            && bound
    }
}

impl SnapshotLine {
    /// Parses every non-empty line of `sources.log`, oldest first.
    ///
    /// # Errors
    ///
    /// Returns an error naming the first line that is not a `sources_snapshot` event of the
    /// documented shape.
    pub fn parse_log(contents: &str) -> Result<Vec<Self>> {
        contents
            .lines()
            .enumerate()
            .filter(|(_, line)| !line.trim().is_empty())
            .map(|(index, line)| {
                let snapshot: Self = serde_json::from_str(line).with_context(|| {
                    format!("sources.log line {} is malformed: {line}", index + 1)
                })?;
                ensure!(
                    snapshot.event == "sources_snapshot",
                    "sources.log line {} has event {:?}, expected \"sources_snapshot\"",
                    index + 1,
                    snapshot.event
                );
                Ok(snapshot)
            })
            .collect()
    }

    fn sources(&self) -> &[LoggedSource] {
        &self.sources_snapshot.sources
    }

    /// Checks the invariants every snapshot must hold: responses never exceed requests, every
    /// status is known, identifiers are unique, and at most one source is selected.
    ///
    /// # Errors
    ///
    /// Returns an error counting the violations, each of which is logged.
    pub fn check_invariants(&self) -> Result<()> {
        let mut violations = 0;
        for source in self.sources() {
            if source.stats.responses > source.stats.requests {
                warn!(?source, "responses exceed requests");
                violations += 1;
            }
            if !STATUSES.contains(&source.health.status.as_str()) {
                warn!(?source, "unknown status");
                violations += 1;
            }
        }
        let mut identifiers: Vec<&str> = self
            .sources()
            .iter()
            .map(|source| source.identifier.as_str())
            .collect();
        identifiers.sort_unstable();
        for pair in identifiers.windows(2).filter(|pair| pair[0] == pair[1]) {
            warn!(identifier = pair[0], "source appears more than once");
            violations += 1;
        }
        let selected = self.sources().iter().filter(|s| s.is_selected()).count();
        if selected > 1 {
            warn!(selected, "more than one source selected");
            violations += 1;
        }
        ensure!(
            violations == 0,
            "the snapshot at {} breaks {violations} invariant(s)",
            self.timestamp
        );
        Ok(())
    }

    /// Checks that no source's counters went down since `earlier`.
    ///
    /// # Errors
    ///
    /// Returns an error counting the sources whose requests or responses decreased, each of
    /// which is logged.
    pub fn check_counters_since(&self, earlier: &Self) -> Result<()> {
        let mut decreased = 0;
        for before in earlier.sources() {
            let Some(after) = self
                .sources()
                .iter()
                .find(|source| source.identifier == before.identifier)
            else {
                continue;
            };
            if after.stats.requests < before.stats.requests
                || after.stats.responses < before.stats.responses
            {
                warn!(?before, ?after, "counters decreased");
                decreased += 1;
            }
        }
        ensure!(
            decreased == 0,
            "{decreased} source(s) have counters that decreased between {} and {}",
            earlier.timestamp,
            self.timestamp
        );
        Ok(())
    }

    /// Reads and parses the `sources.log` at `path`. A missing file holds no snapshots yet.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read or does not parse.
    pub fn read_log(path: &Path) -> Result<Vec<Self>> {
        match fs::read_to_string(path) {
            Ok(contents) => Self::parse_log(&contents),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error).with_context(|| format!("failed to read {}", path.display())),
        }
    }

    pub fn ntp_sources(&self) -> impl Iterator<Item = &LoggedSource> {
        self.sources()
            .iter()
            .filter(|source| source.source_type == "ntp")
    }

    /// NTP sources other than Amazon Time Sync, which in the default configuration are the
    /// `time.aws.com` pool.
    pub fn pool_sources(&self) -> impl Iterator<Item = &LoggedSource> {
        self.ntp_sources()
            .filter(|source| !AMAZON_TIME_SYNC.contains(&source.identifier.as_str()))
    }

    /// The one Amazon Time Sync source.
    ///
    /// # Errors
    ///
    /// Returns an error unless exactly one NTP source is Amazon Time Sync.
    pub fn time_sync_source(&self) -> Result<&LoggedSource> {
        let sources: Vec<&LoggedSource> = self
            .ntp_sources()
            .filter(|source| AMAZON_TIME_SYNC.contains(&source.identifier.as_str()))
            .collect();
        match sources.as_slice() {
            [source] => Ok(source),
            _ => bail!("expected one Amazon Time Sync row, found {sources:?}"),
        }
    }

    /// # Errors
    ///
    /// Returns an error unless exactly one source is selected.
    pub fn check_one_selected(&self) -> Result<()> {
        let selected: Vec<&str> = self
            .sources()
            .iter()
            .filter(|source| source.is_selected())
            .map(|source| source.identifier.as_str())
            .collect();
        info!(?selected, "selected sources");
        ensure!(
            selected.len() == 1,
            "expected exactly one selected source with reachable sources, found {selected:?}"
        );
        Ok(())
    }

    /// A source the daemon keeps polling must show more requests than in `earlier`.
    ///
    /// # Errors
    ///
    /// Returns an error if the requests of `identifier` did not grow.
    pub fn check_requests_grew_since(&self, earlier: &Self, identifier: &str) -> Result<()> {
        let requests = |snapshot: &Self| {
            snapshot
                .sources()
                .iter()
                .find(|source| source.identifier == identifier)
                .map_or(0, |source| source.stats.requests)
        };
        let (before, after) = (requests(earlier), requests(self));
        info!(
            identifier,
            requests_before = before,
            requests_after = after,
            "requests between snapshots"
        );
        ensure!(
            after > before,
            "{identifier}: requests did not grow between snapshots ({before} then {after})"
        );
        Ok(())
    }

    /// When the snapshot was taken.
    ///
    /// # Errors
    ///
    /// Returns an error if the timestamp is not RFC 3339.
    pub fn taken_at(&self) -> Result<DateTime<Utc>> {
        Ok(DateTime::parse_from_rfc3339(&self.timestamp)
            .with_context(|| format!("invalid snapshot timestamp {:?}", self.timestamp))?
            .with_timezone(&Utc))
    }

    /// Time since the snapshot was taken.
    ///
    /// # Errors
    ///
    /// Returns an error if the timestamp is not RFC 3339.
    pub fn age(&self) -> Result<Duration> {
        Ok((Utc::now() - self.taken_at()?).to_std().unwrap_or_default())
    }
}

/// One row of the `cbctl sources` table, one cell per [`HEADERS`] column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableRow {
    pub source: String,
    pub source_type: String,
    pub status: String,
    pub selected: String,
    pub latency: String,
    pub source_clock_error_bound: String,
    pub poll: String,
    pub responses: u64,
    pub requests: u64,
}

/// Parses one table row. Cells are separated by runs of two or more whitespace characters, since
/// single spaces occur inside cells such as `1h 12m ago` and `141 us`.
impl TryFrom<&str> for TableRow {
    type Error = Error;

    fn try_from(line: &str) -> Result<Self> {
        let cells = split_cells(line);
        let Ok(
            [
                source,
                source_type,
                status,
                selected,
                latency,
                bound,
                poll,
                counts,
            ],
        ) = <[&str; 8]>::try_from(cells.as_slice())
        else {
            bail!(
                "row {line:?} has {} cells, expected {}",
                cells.len(),
                HEADERS.len()
            );
        };
        let (responses, requests) = counts
            .split_once('/')
            .context("no `/` between responses and requests")
            .and_then(|(responses, requests)| Ok((responses.parse()?, requests.parse()?)))
            .with_context(|| format!("row {line:?} has malformed counts {counts:?}"))?;
        Ok(Self {
            source: source.to_owned(),
            source_type: source_type.to_owned(),
            status: status.to_owned(),
            selected: selected.to_owned(),
            latency: latency.to_owned(),
            source_clock_error_bound: bound.to_owned(),
            poll: poll.to_owned(),
            responses,
            requests,
        })
    }
}

/// The parsed output of `cbctl sources`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    pub rows: Vec<TableRow>,
    /// The `[ Snapshot from ... ]` footer line.
    pub footer: String,
    pub stale_warning: Option<String>,
}

/// Parses `cbctl sources` output: the header, one row per source, a blank line, the snapshot
/// footer and an optional stale warning.
impl TryFrom<&str> for Table {
    type Error = Error;

    fn try_from(output: &str) -> Result<Self> {
        let mut lines = output.lines();
        let header = lines.next().context("cbctl sources printed nothing")?;
        ensure!(
            split_cells(header) == HEADERS,
            "unexpected header {header:?}, expected the columns {HEADERS:?}"
        );
        let rows = lines
            .by_ref()
            .take_while(|line| !line.is_empty())
            .map(TableRow::try_from)
            .collect::<Result<_>>()?;
        let footer = lines
            .next()
            .context("no snapshot footer after the table")?
            .to_owned();
        ensure!(
            footer.starts_with("[ Snapshot from ") && footer.ends_with(" ago) ]"),
            "unexpected footer {footer:?}"
        );
        let stale_warning = lines.next().map(str::to_owned);
        if let Some(warning) = &stale_warning {
            ensure!(
                warning.starts_with("[ WARNING: snapshot is ")
                    && warning.ends_with("clockbound daemon appears to have stopped logging ]"),
                "unexpected line after the footer {warning:?}"
            );
        }
        ensure!(lines.next().is_none(), "unexpected output after the footer");
        Ok(Self {
            rows,
            footer,
            stale_warning,
        })
    }
}

impl Table {
    pub fn row(&self, source: &str) -> Option<&TableRow> {
        self.rows.iter().find(|row| row.source == source)
    }

    /// When the rendered snapshot was taken, from the footer, to the whole second.
    ///
    /// # Errors
    ///
    /// Returns an error if the footer holds no RFC 3339 timestamp.
    pub fn snapshot_time(&self) -> Result<DateTime<Utc>> {
        let timestamp = self
            .footer
            .strip_prefix("[ Snapshot from ")
            .and_then(|rest| rest.split_once(" ("))
            .map(|(timestamp, _)| timestamp)
            .with_context(|| format!("no timestamp in the footer {:?}", self.footer))?;
        Ok(DateTime::parse_from_rfc3339(timestamp)
            .with_context(|| format!("invalid footer timestamp {timestamp:?}"))?
            .with_timezone(&Utc))
    }

    /// Checks that the table renders `snapshot` faithfully: one row per logged source, in the
    /// same order, each agreeing with its source.
    ///
    /// # Errors
    ///
    /// Returns an error counting the rows that disagree, each of which is logged.
    pub fn check_renders(&self, snapshot: &SnapshotLine) -> Result<()> {
        let sources = snapshot.sources();
        ensure!(
            sources.len() == self.rows.len(),
            "the table has {} rows but the snapshot has {} sources",
            self.rows.len(),
            sources.len()
        );
        let mut mismatches = 0;
        for (source, row) in sources.iter().zip(&self.rows) {
            if source != row {
                warn!(?source, ?row, "row does not render its source");
                mismatches += 1;
            }
        }
        ensure!(
            mismatches == 0,
            "{mismatches} row(s) of cbctl sources do not match sources.log"
        );
        Ok(())
    }
}

/// Splits a line into cells on runs of two or more whitespace characters, whatever their width.
fn split_cells(line: &str) -> Vec<&str> {
    static CELL_SEPARATOR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\s{2,}").expect("the separator pattern is valid"));
    CELL_SEPARATOR
        .split(line.trim())
        .filter(|cell| !cell.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = r#"{"timestamp":"2026-07-16T14:34:00Z","event":"sources_snapshot","sources_snapshot":{"sources":[{"type":"ntp","identifier":"169.254.169.123:123","poll_interval_sec":2.0,"health":{"selected_at":"2026-07-16T13:22:01Z","deselected_at":null,"status":"SYNCHRONIZED"},"stats":{"requests":512,"responses":508,"latency_ns":{"min":128400,"median":141200,"max":155000},"source_clock_error_bound_ns":{"min":27800,"median":30100,"max":31200},"window_duration_sec":600}},{"type":"ntp","identifier":"192.0.2.1:123","poll_interval_sec":16.0,"health":{"selected_at":null,"deselected_at":null,"status":"UNKNOWN"},"stats":{"requests":4,"responses":0,"latency_ns":null,"source_clock_error_bound_ns":null,"window_duration_sec":0}}]},"version":"3.0.0"}"#;

    const TABLE: &str = "\
SOURCE               TYPE  STATUS        SELECTED  LATENCY  SOURCE_CLOCK_ERROR_BOUND  POLL  RESPONSES/REQUESTS
169.254.169.123:123  ntp   SYNCHRONIZED  selected   141 us                   30.1 us    2s  508/512
192.0.2.1:123        ntp   UNKNOWN       never           —                         —   16s  0/4

[ Snapshot from 2026-07-16T14:34:00Z (21s ago) ]
";

    #[test]
    fn parses_log_and_table_and_they_match() {
        let snapshots = SnapshotLine::parse_log(LINE).unwrap();
        let table = Table::try_from(TABLE).unwrap();
        assert_eq!(table.rows.len(), 2);
        let unanswered = table.row("192.0.2.1:123").unwrap();
        assert_eq!(unanswered.latency, NULL_VALUE);
        assert_eq!((unanswered.responses, unanswered.requests), (0, 4));
        assert!(table.stale_warning.is_none());
        table.check_renders(&snapshots[0]).unwrap();
        snapshots[0].check_invariants().unwrap();
    }

    #[test]
    fn footer_names_the_snapshot_time() {
        let snapshots = SnapshotLine::parse_log(LINE).unwrap();
        let table = Table::try_from(TABLE).unwrap();
        assert_eq!(
            table.snapshot_time().unwrap(),
            snapshots[0].taken_at().unwrap()
        );
    }

    #[test]
    fn detects_a_mismatched_counter() {
        let snapshots = SnapshotLine::parse_log(LINE).unwrap();
        let table = Table::try_from(TABLE.replace("0/4", "1/4").as_str()).unwrap();
        assert!(table.check_renders(&snapshots[0]).is_err());
    }

    #[test]
    fn cells_split_on_any_wide_gap_but_not_inside_a_cell() {
        let row = TableRow::try_from(
            "192.0.2.1:123\t\tntp      UNKNOWN  1h 12m ago  141 us  30.1 us   16s  0/4",
        )
        .unwrap();
        assert_eq!(row.source_type, "ntp");
        assert_eq!(row.selected, "1h 12m ago");
        assert_eq!(row.latency, "141 us");
        assert_eq!((row.responses, row.requests), (0, 4));
    }

    #[test]
    fn rejects_malformed_counts() {
        assert!(Table::try_from(TABLE.replace("0/4", "0-4").as_str()).is_err());
    }

    #[test]
    fn parses_header_only_table_and_stale_warning() {
        let output = "\
SOURCE  TYPE  STATUS  SELECTED  LATENCY  SOURCE_CLOCK_ERROR_BOUND  POLL  RESPONSES/REQUESTS

[ Snapshot from 2026-07-16T14:34:00Z (3m 1s ago) ]
[ WARNING: snapshot is 3m 1s old - clockbound daemon appears to have stopped logging ]
";
        let table = Table::try_from(output).unwrap();
        assert!(table.rows.is_empty());
        assert!(table.stale_warning.is_some());
    }

    #[test]
    fn rejects_a_wrong_header() {
        assert!(Table::try_from("SOURCE  TYPE\n\n[ Snapshot from x (1s ago) ]\n").is_err());
    }

    #[test]
    fn rejects_responses_exceeding_requests() {
        let line = LINE.replace(
            r#""requests":4,"responses":0"#,
            r#""requests":4,"responses":5"#,
        );
        let snapshots = SnapshotLine::parse_log(&line).unwrap();
        assert!(snapshots[0].check_invariants().is_err());
    }

    #[test]
    fn rejects_counters_going_backwards() {
        let earlier = SnapshotLine::parse_log(LINE).unwrap().remove(0);
        let later = SnapshotLine::parse_log(&LINE.replace("512", "100"))
            .unwrap()
            .remove(0);
        assert!(later.check_counters_since(&earlier).is_err());
        earlier.check_counters_since(&earlier).unwrap();
    }

    #[test]
    fn rejects_a_non_snapshot_event() {
        let line = LINE.replace(r#""event":"sources_snapshot""#, r#""event":"other""#);
        assert!(SnapshotLine::parse_log(&line).is_err());
    }
}
