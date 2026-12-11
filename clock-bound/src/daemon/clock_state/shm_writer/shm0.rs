//! Writer for the `ClockErrorBoundV2` shared memory segment (shm0).
use nix::sys::time::TimeSpec;
use tracing::{info, warn};

use crate::{
    daemon::{
        clock_parameters::ClockParameters,
        clock_state::system_clock_discipliner::ClockCorrection,
        time::{
            Duration, Instant, TscCount,
            tsc::{Period, Skew},
        },
    },
    shm::{
        ClockErrorBound, ClockErrorBoundGeneric, ClockErrorBoundLayoutVersion, ClockStatus,
        ShmWrite,
    },
};

/// Writes the `ClockErrorBoundV2` layout to the shm0 memory segment.
#[derive(bon::Builder)]
pub struct Shm0 {
    shm_writer: Box<dyn ShmWrite + Send + Sync>,
    clock_disruption_support_enabled: bool,
    max_drift_ppb: u32,
    disruption_marker: u64,
}

impl Shm0 {
    /// Initialize the `ClockErrorBoundV2` segment on daemon startup.
    ///
    /// ClockBound 2.0 clients rely on the OS system clock to 1) create a timestamp, and 2) grow
    /// the value of the CEB since it was last computed.
    ///
    /// Upon restart, we may be stepping the OS clock. Consequently, we cannot let clients use
    /// data from an existing SHM segment, as this would break all guarantees we must provide.
    /// To be safe, we initialize and write the SHM segment with `ClockStatus::Unknown` BEFORE any
    /// adjustments are done. This will lead to a short period of time during which clients will
    /// see the clock not being useable. We have a fairly aggressive burst mode on start to
    /// minimize this interruption.
    pub fn initialize(&mut self) {
        info!(
            "Initializing SHM segment to status `ClockStatus::Unknown` and zeroing other fields."
        );
        let clock_parameters = ClockParameters {
            tsc_count: TscCount::new(0),
            time: Instant::new(0),
            clock_error_bound: Duration::new(0),
            period: Period::from_seconds(0.0),
            period_max_error: Period::from_seconds(0.0),
            as_of_monotonic: Instant::new(0),
        };
        if let Some(ceb) =
            self.create_shm_snapshot(&clock_parameters, ClockStatus::Unknown, Duration::new(0), 0)
        {
            self.shm_writer.write(&ceb);
        }
    }

    /// Handles `ClockParameters` for SHM0 (`ClockErrorBoundV2`)
    ///
    /// The kernel system clock is used on `ClockErrorBoundV2` client reads, so the error between
    /// it and the `ClockBound` clock must be accounted for, hence the [`ClockCorrection`].
    pub fn handle_clock_parameters(
        &mut self,
        clock_parameters: &ClockParameters,
        clock_status: ClockStatus,
        clock_correction: ClockCorrection,
    ) {
        let ClockCorrection::Smooth { correction_ns, rtt } = clock_correction else {
            return;
        };
        let correction = Duration::from_nanos(correction_ns).abs();

        // add the system clock offset and measurement uncertainty to the CEB
        let error_bound_addend = correction + (rtt / 2);

        // The system clock is offset-only. No frequency steering.
        // The kernel automatically drives the frequency based off of the offset. Add
        // that to the drift as worst case error.
        //
        // This inflates the CEB during startup and live migration when system clock
        // frequency does not match the ClockBound calculated one. As the clock settles,
        // this value begins to lower into ~1ppm added in max_drift_ppb
        let Ok(drift_addend_ppb) = u32::try_from(correction.as_nanos()) else {
            warn!(
                correction_ns,
                "Clock correction does not fit in a u32 ppb drift. Skipping writing to SHM."
            );
            return;
        };
        if let Some(ceb) = self.create_shm_snapshot(
            clock_parameters,
            clock_status,
            error_bound_addend,
            drift_addend_ppb,
        ) {
            self.shm_writer.write(&ceb);
        }
    }

    /// Handle a clock disruption event for the shm0 segment.
    ///
    /// Writes the raw `ClockParameters` straight through with `ClockStatus::Disrupted` (no
    /// offset/rtt measurement), updating the disruption marker first.
    pub fn handle_disruption(
        &mut self,
        clock_parameters: &ClockParameters,
        new_disruption_marker: u64,
    ) {
        self.disruption_marker = new_disruption_marker;
        if let Some(ceb) = self.create_shm_snapshot(
            clock_parameters,
            ClockStatus::Disrupted,
            Duration::new(0),
            0,
        ) {
            self.shm_writer.write(&ceb);
        }
    }

    /// Build the `ClockErrorBoundV2` layout for the shm0 memory segment.
    ///
    /// `error_bound_addend` is added to the clock error bound and `drift_addend_ppb` to the max
    /// drift. The `clock_parameters` are used untouched.
    fn create_shm_snapshot(
        &self,
        clock_parameters: &ClockParameters,
        clock_status: ClockStatus,
        error_bound_addend: Duration,
        drift_addend_ppb: u32,
    ) -> Option<ClockErrorBound> {
        // XXX: here as_of is the CLOCK_MONOTONIC_COARSE timestamp taken *before* the clock
        // parameters were computed.
        let as_of = TimeSpec::from(clock_parameters.as_of_monotonic);
        let void_after = as_of + TimeSpec::new(1000, 0);

        let bound_nsec = (clock_parameters.clock_error_bound + error_bound_addend).as_nanos();

        // The shared memory segment layout V2 (for ClockBound 2.0 clients) does not have a field
        // to distinguish between the growth of the CEB due to the hardware worse case, from the
        // growth due to the fact our period estimate is ... an estimate, and carry some residual
        // skew. Consequently, we squash the two notions into one, so that the clients can grow the
        // CEB correctly, accounting for the duration between `as_of` and the instant they read the
        // clock.
        let software_skew =
            Skew::from_period_and_error(clock_parameters.period, clock_parameters.period_max_error);
        let Some(software_skew_ppb) = software_skew.to_ppb() else {
            tracing::error!(
                "Software skew is too large to be expressed as a ppb. Skipping writing to SHM."
            );
            return None;
        };
        let Some(max_drift_ppb) = self
            .max_drift_ppb
            .checked_add(software_skew_ppb)
            .and_then(|ppb| ppb.checked_add(drift_addend_ppb))
        else {
            warn!(
                max_drift_ppb = self.max_drift_ppb,
                software_skew_ppb,
                drift_addend_ppb,
                "Max drift ppb overflowed. Skipping writing to SHM."
            );
            return None;
        };

        // Build the ClockErrorBound::V2 layout.
        let ceb = ClockErrorBoundGeneric::builder()
            .as_of(as_of)
            .void_after(void_after)
            .bound_nsec(bound_nsec)
            .disruption_marker(self.disruption_marker)
            .max_drift_ppb(max_drift_ppb)
            .clock_status(clock_status)
            .clock_disruption_support_enabled(self.clock_disruption_support_enabled)
            .build(ClockErrorBoundLayoutVersion::V2);

        Some(ceb)
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{MockShmWriter, create_test_clock_parameters};
    use super::*;
    use crate::daemon::time::{Duration, Instant, tsc::Period};
    use rstest::rstest;

    #[rstest]
    #[case::synchronized(ClockStatus::Synchronized)]
    #[case::unknown(ClockStatus::Unknown)]
    #[case::free_running(ClockStatus::FreeRunning)]
    #[case::disrupted(ClockStatus::Disrupted)]
    fn create_shm_snapshot_builds_expected_v2(#[case] clock_status: ClockStatus) {
        let as_of = Instant::from_nanos(3_000_000_000);
        let bound_nsec = 500;
        let max_drift_ppb = 15_000;
        let disruption_marker = 345;
        let clock_disruption_support_enabled = true;
        let expected_ceb_v2 = ClockErrorBoundGeneric::builder()
            .as_of(TimeSpec::try_from(as_of).unwrap())
            .void_after(TimeSpec::try_from(as_of + Duration::from_secs(1000)).unwrap())
            .bound_nsec(bound_nsec)
            .disruption_marker(disruption_marker)
            .max_drift_ppb(max_drift_ppb + 10000000) // Clock params have 1% period error, in PPB
            .clock_status(clock_status)
            .clock_disruption_support_enabled(clock_disruption_support_enabled)
            .build(ClockErrorBoundLayoutVersion::V2);

        let clock_parameters = create_test_clock_parameters()
            .tsc_count(1_000_000)
            .clock_error_bound_nanos(500)
            .time_nanos(3_000_000_000)
            .call();

        // The pure snapshot builder never touches the segment, so no write is expected.
        let mut shm_writer = MockShmWriter::new();
        shm_writer.expect_write().times(0);

        let shm0 = Shm0::builder()
            .shm_writer(Box::new(shm_writer))
            .clock_disruption_support_enabled(clock_disruption_support_enabled)
            .max_drift_ppb(max_drift_ppb)
            .disruption_marker(disruption_marker)
            .build();

        let ceb = shm0
            .create_shm_snapshot(&clock_parameters, clock_status, Duration::new(0), 0)
            .expect("a valid snapshot is produced for in-range skew");
        assert_eq!(ceb, expected_ceb_v2);
    }

    /// When the software skew cannot be expressed as a ppb the snapshot is skipped (`None`) so the
    /// caller leaves the segment unchanged.
    #[test]
    fn create_shm_snapshot_skips_when_skew_too_large() {
        let mut clock_parameters = create_test_clock_parameters()
            .tsc_count(1_000_000)
            .clock_error_bound_nanos(500)
            .time_nanos(3_000_000_000)
            .call();
        // A period error far larger than the period produces a skew that cannot fit in a ppb.
        clock_parameters.period_max_error = Period::from_seconds(1e9);

        let mut shm_writer = MockShmWriter::new();
        shm_writer.expect_write().times(0);

        let shm0 = Shm0::builder()
            .shm_writer(Box::new(shm_writer))
            .clock_disruption_support_enabled(true)
            .max_drift_ppb(15_000)
            .disruption_marker(0)
            .build();

        assert!(
            shm0.create_shm_snapshot(
                &clock_parameters,
                ClockStatus::Synchronized,
                Duration::new(0),
                0,
            )
            .is_none()
        );
    }

    #[test]
    fn handle_clock_parameters_shm0_smooth_adds_correction() {
        let clock_parameters = create_test_clock_parameters()
            .clock_error_bound_nanos(1000)
            .tsc_count(1000)
            .time_nanos(123_000)
            .call();
        let clock_status = ClockStatus::Synchronized;
        let max_drift_ppb = 5_000;

        let mut shm_writer = MockShmWriter::new();
        shm_writer
            .expect_write()
            .withf(move |ceb: &ClockErrorBound| {
                // 1000 + |-300| + 40 / 2
                ceb.bound_nsec() == 1320
                    // 5000 + 10_000_000 (1% period error) + |-300|
                    && ceb.max_drift_ppb() == 10_005_300
                    && ceb.clock_status() == clock_status
            })
            .times(1)
            .return_const(());

        let mut shm0 = Shm0::builder()
            .shm_writer(Box::new(shm_writer))
            .clock_disruption_support_enabled(false)
            .max_drift_ppb(max_drift_ppb)
            .disruption_marker(0)
            .build();

        shm0.handle_clock_parameters(
            &clock_parameters,
            clock_status,
            ClockCorrection::Smooth {
                correction_ns: -300,
                rtt: Duration::from_nanos(40),
            },
        );
    }

    #[rstest::rstest]
    #[case::correction_exceeds_u32(i64::from(u32::MAX) + 1, 0)]
    #[case::sum_exceeds_u32(1, u32::MAX)]
    fn handle_clock_parameters_shm0_overflow_returns_early(
        #[case] correction_ns: i64,
        #[case] max_drift_ppb: u32,
    ) {
        let clock_parameters = create_test_clock_parameters()
            .clock_error_bound_nanos(1000)
            .tsc_count(1000)
            .time_nanos(123_000)
            .call();

        let mut shm_writer = MockShmWriter::new();
        shm_writer.expect_write().times(0);

        let mut shm0 = Shm0::builder()
            .shm_writer(Box::new(shm_writer))
            .clock_disruption_support_enabled(false)
            .max_drift_ppb(max_drift_ppb)
            .disruption_marker(0)
            .build();

        shm0.handle_clock_parameters(
            &clock_parameters,
            ClockStatus::Synchronized,
            ClockCorrection::Smooth {
                correction_ns,
                rtt: Duration::from_nanos(40),
            },
        );
    }

    #[test]
    fn handle_clock_parameters_shm0_step_returns_early() {
        let clock_parameters = create_test_clock_parameters()
            .clock_error_bound_nanos(1000)
            .tsc_count(1000)
            .time_nanos(123_000)
            .call();

        let mut shm_writer = MockShmWriter::new();
        shm_writer.expect_write().times(0);

        let mut shm0 = Shm0::builder()
            .shm_writer(Box::new(shm_writer))
            .clock_disruption_support_enabled(false)
            .max_drift_ppb(0)
            .disruption_marker(0)
            .build();

        shm0.handle_clock_parameters(
            &clock_parameters,
            ClockStatus::Synchronized,
            ClockCorrection::Step {
                step_ns: 5_000_000_000,
                rtt: Duration::from_nanos(40),
            },
        );
    }

    #[test]
    fn test_initialize_ceb_v2_shm() {
        let clock_disruption_support_enabled = false;
        let expected_max_drift_ppb = 15_000;
        let expected_disruption_marker = 0;
        let mut shm_writer = MockShmWriter::new();
        shm_writer
            .expect_write()
            .withf(move |ceb: &ClockErrorBound| {
                ceb.void_after()
                    == ceb.as_of() + TimeSpec::from_duration(std::time::Duration::from_secs(1000))
                    && ceb.bound_nsec() == 0
                    && ceb.disruption_marker() == expected_disruption_marker
                    && ceb.max_drift_ppb() == expected_max_drift_ppb
                    && ceb.clock_status() == ClockStatus::Unknown
                    && ceb.clock_disruption_support_enabled() == clock_disruption_support_enabled
            })
            .times(1)
            .return_const(());
        let mut shm0 = Shm0::builder()
            .shm_writer(Box::new(shm_writer))
            .clock_disruption_support_enabled(clock_disruption_support_enabled)
            .max_drift_ppb(expected_max_drift_ppb)
            .disruption_marker(expected_disruption_marker)
            .build();
        assert_eq!(shm0.disruption_marker, expected_disruption_marker);
        shm0.initialize();
    }

    #[test]
    fn handle_disruption() {
        let clock_disruption_support_enabled = false;
        let max_drift_ppb = 0;
        let initial_disruption_marker = 0;
        let final_disruption_marker = 1;
        let clock_parameters = create_test_clock_parameters()
            .clock_error_bound_nanos(1000)
            .tsc_count(1000)
            .time_nanos(123_000)
            .call();

        let mut shm_writer = MockShmWriter::new();
        shm_writer
            .expect_write()
            .withf(move |ceb: &ClockErrorBound| {
                ceb.void_after()
                    == ceb.as_of() + TimeSpec::from_duration(std::time::Duration::from_secs(1000))
                    && ceb.disruption_marker() == final_disruption_marker
                    && ceb.max_drift_ppb() == 10000000  // Clock params have 1% period error, in PPB
                    && ceb.clock_status() == ClockStatus::Disrupted
                    && ceb.clock_disruption_support_enabled() == clock_disruption_support_enabled
            })
            .times(1)
            .return_const(());

        let mut shm0 = Shm0::builder()
            .shm_writer(Box::new(shm_writer))
            .clock_disruption_support_enabled(clock_disruption_support_enabled)
            .max_drift_ppb(max_drift_ppb)
            .disruption_marker(initial_disruption_marker)
            .build();
        assert_eq!(shm0.disruption_marker, initial_disruption_marker);
        shm0.handle_disruption(&clock_parameters, final_disruption_marker);
        assert_eq!(shm0.disruption_marker, final_disruption_marker);
    }
}
