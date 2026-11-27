//! The expected output of `cbctl status`: its exit code and stderr on the failures the test
//! expects, and the layout of its stdout under each clock status.

use std::process::Output;

use indoc::indoc;
use regex::Regex;

/// Exit code of `cbctl status` when the segment cannot be read.
const EXIT_CODE_FAILURE: i32 = 1;
/// Stderr of `cbctl status` when the segment does not exist.
const NOT_FOUND_ERROR: &str = "cbctl status: the ClockBound shared memory segment was not found\n\
                               (/var/run/clockbound/shm1).\n";
/// Stderr of `cbctl status` when the daemon has not completed writing the segment.
const INCOMPLETE_ERROR: &str = "cbctl status: the ClockBound shared memory segment has incomplete \
                                clock parameters\n(/var/run/clockbound/shm1).\n";

/// The `cbctl status` output, with a `<placeholder>` for each value.
const STATUS_TEMPLATE: &str = indoc! {"
    Clock status                  <status>
    Current time                  <current_time>
      Clock error bound (+/-)     <current_error_bound>
      Clock error bound growth    <current_error_bound_growth>
      Counter value               <counter>

    Last clock sync               <timestamp><last_sync_age>
      Clock error bound (+/-)     <error_bound>
      Counter value               <counter>
      Counter period              <period>
      Counter period error (+/-)  <rate>
      Counter frequency           <frequency>
      Valid until                 <timestamp><valid_until_remaining>

    Disruption support            <disruption_support>
"};
/// A timestamp, e.g. `2026-09-29T17:42:00.694821000Z`.
const TIMESTAMP: &str = r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{9}Z";
/// An error bound, e.g. `412 ns`, `67.60 us` or `4.568 ms`.
const ERROR_BOUND: &str = r"\d+(\.\d+)? (ns|us|ms|s)";
/// A rate, e.g. `15040 ppb`.
const RATE: &str = r"\d+ ppb";
/// A counter value, e.g. `3847592014882`.
const COUNTER: &str = r"\d+";
/// A duration, e.g. `2s`, `16m 38s` or `1d 1h`.
const DURATION: &str = r"\d+[smhd]( \d+[smh])?";
/// A counter period, e.g. `0.29411765 ns`.
const PERIOD: &str = r"\d+(\.\d+)? (ns|us|ms|s)";
/// A counter frequency, e.g. `3.4000000 GHz`.
const FREQUENCY: &str = r"\d+(\.\d+)? (Hz|kHz|MHz|GHz)";

/// Whether `output` is the failure `cbctl status` reports when the segment does not exist.
pub(super) fn is_not_found(output: &Output) -> bool {
    is_failure_with(output, NOT_FOUND_ERROR)
}

/// Whether `output` is a failure `cbctl status` reports while the daemon starts: the segment does
/// not exist yet, or its clock parameters are incomplete.
pub(super) fn is_startup_error(output: &Output) -> bool {
    is_not_found(output) || is_failure_with(output, INCOMPLETE_ERROR)
}

/// Whether `output` is a failed read with nothing on stdout and exactly `stderr` on stderr.
fn is_failure_with(output: &Output, stderr: &str) -> bool {
    output.status.code() == Some(EXIT_CODE_FAILURE)
        && output.stdout.is_empty()
        && output.stderr == stderr.as_bytes()
}

/// Whether `stdout` has the layout of `cbctl status` output under any clock status.
pub(super) fn is_valid_status_output(stdout: &str) -> bool {
    STATUS_LAYOUTS
        .iter()
        .any(|layout| layout.regex().is_match(stdout))
}

/// How the `cbctl status` output varies with the clock status.
struct StatusLayout {
    /// The clock status, as printed.
    name: &'static str,
    /// Whether the current time values are printed, rather than `-`.
    trusted: bool,
    /// The direction printed after "Valid until", or `None` when no relative times are printed.
    valid_until_direction: Option<&'static str>,
}

/// The layout of the `cbctl status` output under each clock status.
const STATUS_LAYOUTS: [StatusLayout; 4] = [
    StatusLayout {
        name: "SYNCHRONIZED",
        trusted: true,
        valid_until_direction: Some("left"),
    },
    StatusLayout {
        name: "FREE_RUNNING",
        trusted: true,
        valid_until_direction: Some("left"),
    },
    StatusLayout {
        name: "DISRUPTED",
        trusted: false,
        valid_until_direction: None,
    },
    // `left` when the daemon publishes UNKNOWN (VMClock failed), `ago` once the reader expires
    // the segment past `void_after`.
    StatusLayout {
        name: "UNKNOWN",
        trusted: false,
        valid_until_direction: Some("left|ago"),
    },
];

impl StatusLayout {
    /// The regex the whole `cbctl status` output matches under this layout.
    fn regex(&self) -> Regex {
        let (current_time, current_error_bound, current_error_bound_growth) = if self.trusted {
            (TIMESTAMP, ERROR_BOUND, RATE)
        } else {
            ("-", "-", "-")
        };
        let (last_sync_age, valid_until_remaining) = match self.valid_until_direction {
            Some(direction) => (
                format!(r"  \({DURATION} ago\)"),
                format!(r"  \({DURATION} ({direction})\)"),
            ),
            None => (String::new(), String::new()),
        };

        let replacements = [
            ("<status>", self.name),
            ("<current_time>", current_time),
            ("<current_error_bound>", current_error_bound),
            ("<current_error_bound_growth>", current_error_bound_growth),
            ("<last_sync_age>", &last_sync_age),
            ("<valid_until_remaining>", &valid_until_remaining),
            ("<timestamp>", TIMESTAMP),
            ("<error_bound>", ERROR_BOUND),
            ("<counter>", COUNTER),
            ("<period>", PERIOD),
            ("<rate>", RATE),
            ("<frequency>", FREQUENCY),
            ("<disruption_support>", "(On|Off)"),
        ];
        // `regex::escape` leaves `<` and `>` alone, so the placeholders survive it.
        let mut pattern = regex::escape(STATUS_TEMPLATE);
        for (placeholder, value) in replacements {
            pattern = pattern.replace(placeholder, value);
        }
        Regex::new(&format!(r"\A{pattern}\z")).expect("the cbctl status layout is a valid regex")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The synchronized output from the `cbctl status` render tests.
    const SYNCHRONIZED: &str = indoc! {"
        Clock status                  SYNCHRONIZED
        Current time                  2026-09-29T17:42:03.094821000Z
          Clock error bound (+/-)     67.60 us
          Clock error bound growth    15040 ppb
          Counter value               3855752014882

        Last clock sync               2026-09-29T17:42:00.694821000Z  (2s ago)
          Clock error bound (+/-)     31.50 us
          Counter value               3847592014882
          Counter period              0.29411765 ns
          Counter period error (+/-)  40 ppb
          Counter frequency           3.4000000 GHz
          Valid until                 2026-09-29T17:58:40.694821000Z  (16m 38s left)

        Disruption support            On
    "};

    /// The disrupted output from the `cbctl status` render tests.
    const DISRUPTED: &str = indoc! {"
        Clock status                  DISRUPTED
        Current time                  -
          Clock error bound (+/-)     -
          Clock error bound growth    -
          Counter value               3983592014882

        Last clock sync               2026-09-29T17:42:00.694821000Z
          Clock error bound (+/-)     31.50 us
          Counter value               3847592014882
          Counter period              0.29411765 ns
          Counter period error (+/-)  40 ppb
          Counter frequency           3.4000000 GHz
          Valid until                 2026-09-29T17:58:40.694821000Z

        Disruption support            On
    "};

    #[test]
    fn is_valid_status_output_accepts_valid_layouts_and_rejects_a_missing_line() {
        assert!(is_valid_status_output(SYNCHRONIZED));
        assert!(is_valid_status_output(DISRUPTED));
        let missing_line =
            SYNCHRONIZED.replace("  Counter period              0.29411765 ns\n", "");
        assert!(!is_valid_status_output(&missing_line));
    }
}
