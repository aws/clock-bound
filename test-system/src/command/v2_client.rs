//! ClockBound 2.x client API compatibility check.
//!
//! This program deliberately uses the ClockBound 2.x names from
//! `clock_bound::client` (`ClockBoundClient`, `ClockBoundError`,
//! `ClockBoundNowResult`, `CLOCKBOUND_SHM_DEFAULT_PATH`, ...) rather than the
//! crate-root names. Building it is a quick check that changes to the
//! `clock-bound` crate do not break existing 2.x client code.
//!
//! Do not migrate this program to the new names. For an example of the
//! current API, see `examples/client/rust`.
#![expect(
    clippy::cast_possible_truncation,
    clippy::cast_lossless,
    clippy::cast_precision_loss
)]
use clock_bound::client::{
    CLOCKBOUND_SHM_DEFAULT_PATH, ClockBoundClient, ClockBoundError, ClockBoundNowResult,
    ClockStatus, VMCLOCK_SHM_DEFAULT_PATH,
};
use nix::sys::time::TimeSpec;
use tracing::info;

/// Read the clock through the 2.x client API names, then time 100 million reads.
///
/// # Errors
///
/// Returns an error if the client can't be created or read.
pub fn run() -> anyhow::Result<()> {
    let mut clockbound =
        ClockBoundClient::new_with_paths(CLOCKBOUND_SHM_DEFAULT_PATH, VMCLOCK_SHM_DEFAULT_PATH)
            .map_err(|e| client_error("ClockBoundClient::new_with_paths() failed", &e))?;

    let now_result_first: ClockBoundNowResult = clockbound
        .now()
        .map_err(|e| client_error("ClockBoundClient::now() failed", &e))?;

    info!(
        earliest = %format!(
            "{}.{:0>9}",
            now_result_first.earliest.tv_sec(),
            now_result_first.earliest.tv_nsec()
        ),
        latest = %format!(
            "{}.{:0>9}",
            now_result_first.latest.tv_sec(),
            now_result_first.latest.tv_nsec()
        ),
        clock_status = format_clock_status(&now_result_first.clock_status),
        "clockbound now: when called, true time was within [earliest, latest] seconds since Jan 1 1970"
    );

    // Very naive performance benchmark.
    let call_count = 100_000_000;
    let mut now_result_last = now_result_first.clone();
    for _ in 0..call_count {
        now_result_last = clockbound
            .now()
            .map_err(|e| client_error("ClockBoundClient::now() failed", &e))?;
    }

    let duration_seconds =
        calculate_duration_seconds(&now_result_first.earliest, &now_result_last.earliest);

    info!(
        duration_seconds,
        call_count,
        tps = (call_count as f64 / duration_seconds) as i32,
        "timed calls to clockbound now"
    );
    Ok(())
}

/// Wrap a client error, which does not implement [`std::error::Error`], with `detail`.
fn client_error(detail: &str, error: &ClockBoundError) -> anyhow::Error {
    anyhow::anyhow!("{detail}: {error:?}")
}

fn format_clock_status(clock_status: &ClockStatus) -> &str {
    match clock_status {
        ClockStatus::Unknown => "Unknown",
        ClockStatus::Synchronized => "Synchronized",
        ClockStatus::FreeRunning => "FreeRunning",
        ClockStatus::Disrupted => "Disrupted",
    }
}

// Helper function to calculate the time interval between two timestamps held in TimeSpecs.
fn calculate_duration_seconds(start: &TimeSpec, end: &TimeSpec) -> f64 {
    let mut secs: i64 = end.tv_sec() - start.tv_sec();
    let mut nsecs: i64 = end.tv_nsec() - start.tv_nsec();

    if nsecs < 0 {
        nsecs += 1_000_000_000;
        secs -= 1;
    }

    (secs as f64) + (nsecs as f64 / 1_000_000_000_f64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clock_bound::client::ClockBoundErrorKind;
    use errno::Errno;

    #[test]
    fn test_client_error() {
        let details = "Some details about the error";
        let clock_bound_error_details = "ClockBound daemon not running";
        let errno_number = 9999;

        let clock_bound_error = ClockBoundError {
            kind: ClockBoundErrorKind::SegmentNotInitialized,
            errno: Errno(errno_number),
            detail: clock_bound_error_details.to_string(),
        };

        let message = client_error(details, &clock_bound_error).to_string();
        assert!(message.starts_with(details));
        assert!(message.contains(clock_bound_error_details));
    }

    #[test]
    fn test_format_clock_status() {
        let formatted_str = format_clock_status(&ClockStatus::Unknown);
        assert_eq!(formatted_str, "Unknown");

        let formatted_str = format_clock_status(&ClockStatus::Synchronized);
        assert_eq!(formatted_str, "Synchronized");

        let formatted_str = format_clock_status(&ClockStatus::FreeRunning);
        assert_eq!(formatted_str, "FreeRunning");

        let formatted_str = format_clock_status(&ClockStatus::Disrupted);
        assert_eq!(formatted_str, "Disrupted");
    }

    #[test]
    fn test_calculate_duration_seconds() {
        // No wrap of nanoseconds.
        let start = TimeSpec::new(100, 5);
        let end = TimeSpec::new(100, 6);
        let result: f64 = calculate_duration_seconds(&start, &end);
        assert_eq!(result, 0.000_000_001_f64);

        // Wrap of nanoseconds.
        let start = TimeSpec::new(100, 5);
        let end = TimeSpec::new(101, 0);
        let result: f64 = calculate_duration_seconds(&start, &end);
        assert_eq!(result, 0.999_999_995_f64);

        // Same timestamp.
        let start = TimeSpec::new(200, 0);
        let end = TimeSpec::new(200, 0);
        let result: f64 = calculate_duration_seconds(&start, &end);
        assert_eq!(result, 0.0_f64);

        // Negative duration seconds.
        let start = TimeSpec::new(200, 0);
        let end = TimeSpec::new(199, 0);
        let result: f64 = calculate_duration_seconds(&start, &end);
        assert_eq!(result, -1.0_f64);
    }
}
