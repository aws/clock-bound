//! ClockBound Shared Memory
//!
//! This crate implements the low-level IPC functionality to share `ClockErrorBound` data and clock
//! status over a shared memory segment. This crate is meant to be used by the C and Rust versions
//! of the ClockBound client library.

// TODO: prevent clippy from checking for dead code. The writer module is only re-exported publicly
// if the write feature is selected. There may be a better way to do that and re-enable the lint.
#![expect(dead_code)]

// The writer, and the V2 layout it writes for ClockBound 2.x clients, are only compiled for the
// daemon and tests. The client reads the V3 layout only, so a client build has no V2 code.
pub mod header;
mod reader;
mod tsc;
#[cfg(any(test, feature = "daemon"))]
mod writer;

// Re-exports reader and writer. Depending on the enabled features, a given re-export may have no
// in-crate consumer (e.g. ShmReader only under `client`, the writer types only in tests), so allow
// unused_imports rather than gating each one per feature.
pub use reader::ShmReader;
use tsc::read_timestamp_counter_begin;
#[cfg(any(test, feature = "daemon"))]
pub use writer::{ShmWrite, ShmWriter};

use bon::Builder;
use errno::Errno;
use nix::sys::time::{TimeSpec, TimeValLike};
use std::error::Error;
use std::fmt;

use crate::TimeWindow;

#[cfg(any(test, feature = "daemon"))]
pub const CLOCKBOUND_SHM_DEFAULT_PATH_V0: &str = "/var/run/clockbound/shm0";
pub const CLOCKBOUND_SHM_DEFAULT_PATH_V1: &str = "/var/run/clockbound/shm1";
/// The default path of the shared memory segment written by the ClockBound daemon.
///
/// [`Client::new`](crate::Client::new) opens this path. The daemon must be running for the file to
/// exist.
pub const SHM_DEFAULT_PATH: &str = CLOCKBOUND_SHM_DEFAULT_PATH_V1;

const FREE_RUNNING_GRACE_PERIOD: TimeSpec = TimeSpec::new(60, 0);
const NANOS_PER_SECOND: f64 = 1_000_000_000.0;

/// Convenience macro to build a `ShmError::SyscallError` with extra info from errno and custom
/// origin information.
macro_rules! syserror {
    ($msg:expr) => {
        Err($crate::shm::ShmError::SyscallError($msg, ::errno::errno()))
    };
}

pub(crate) use syserror;

/// Enum that holds supported layout of the `ClockErrorBound` stored in the ClockBound daemon
/// shared memory segment.
#[cfg(any(test, feature = "daemon", feature = "test-utils"))]
#[derive(Debug, Copy, Clone, PartialEq)]
pub enum ClockErrorBound {
    #[cfg(any(test, feature = "daemon"))]
    V2(ClockErrorBoundV2),
    V3(ClockErrorBoundV3),
}

#[cfg(any(test, feature = "daemon", feature = "test-utils"))]
impl ClockErrorBound {
    pub fn as_of(&self) -> TimeSpec {
        match self {
            #[cfg(any(test, feature = "daemon"))]
            ClockErrorBound::V2(ceb) => ceb.as_of,
            ClockErrorBound::V3(ceb) => ceb.as_of,
        }
    }

    pub fn void_after(&self) -> TimeSpec {
        match self {
            #[cfg(any(test, feature = "daemon"))]
            ClockErrorBound::V2(ceb) => ceb.void_after,
            ClockErrorBound::V3(ceb) => ceb.void_after,
        }
    }

    pub fn bound_nsec(&self) -> i64 {
        match self {
            #[cfg(any(test, feature = "daemon"))]
            ClockErrorBound::V2(ceb) => ceb.bound_nsec,
            ClockErrorBound::V3(ceb) => ceb.bound_nsec,
        }
    }

    pub fn max_drift_ppb(&self) -> u32 {
        match self {
            #[cfg(any(test, feature = "daemon"))]
            ClockErrorBound::V2(ceb) => ceb.max_drift_ppb,
            ClockErrorBound::V3(ceb) => ceb.max_drift_ppb,
        }
    }

    pub fn clock_status(&self) -> ClockStatus {
        match self {
            #[cfg(any(test, feature = "daemon"))]
            ClockErrorBound::V2(ceb) => ceb.clock_status,
            ClockErrorBound::V3(ceb) => ceb.clock_status,
        }
    }

    pub fn disruption_marker(&self) -> u64 {
        match self {
            #[cfg(any(test, feature = "daemon"))]
            ClockErrorBound::V2(ceb) => ceb.disruption_marker,
            ClockErrorBound::V3(ceb) => ceb.disruption_marker,
        }
    }

    pub fn clock_disruption_support_enabled(&self) -> bool {
        match self {
            #[cfg(any(test, feature = "daemon"))]
            ClockErrorBound::V2(ceb) => ceb.clock_disruption_support_enabled,
            ClockErrorBound::V3(ceb) => ceb.clock_disruption_support_enabled,
        }
    }
}

/// Generic `ClockErrorBound` builder.
#[derive(Builder)]
// Rename auto-generated build() function into build_internal so we have a custom finishing
// function to create the enum variants
#[builder(finish_fn(vis = "", name = build_internal))]
pub struct ClockErrorBoundGeneric {
    #[builder(default)]
    as_of_tsc: u64,

    #[builder(default = TimeSpec::new(0, 0))]
    as_of: TimeSpec,

    #[builder(default = TimeSpec::new(0, 0))]
    void_after: TimeSpec,

    #[builder(default)]
    bound_nsec: i64,

    /// V3 only: the period in seconds per tick.
    #[builder(default)]
    period: f64,

    /// V3 only: the relative error of the period, a dimensionless ratio in `[0, 1)`.
    #[builder(default)]
    period_err: f64,

    #[builder(default)]
    disruption_marker: u64,

    #[builder(default)]
    max_drift_ppb: u32,

    #[builder(default = ClockStatus::Unknown)]
    clock_status: ClockStatus,

    #[builder(default)]
    clock_disruption_support_enabled: bool,
}

impl<S: clock_error_bound_generic_builder::IsComplete> ClockErrorBoundGenericBuilder<S> {
    /// Custom finishing function that builds the V3 layout, the only one a client reads.
    pub fn build_v3(self) -> ClockErrorBoundV3 {
        let ceb = self.build_internal();
        ClockErrorBoundV3::new(
            ceb.as_of_tsc,
            ceb.as_of,
            ceb.void_after,
            ceb.period,
            ceb.period_err,
            ceb.bound_nsec,
            ceb.disruption_marker,
            ceb.max_drift_ppb,
            ceb.clock_status,
            ceb.clock_disruption_support_enabled,
        )
    }
}

#[cfg(any(test, feature = "daemon", feature = "test-utils"))]
impl<S: clock_error_bound_generic_builder::IsComplete> ClockErrorBoundGenericBuilder<S> {
    /// Custom `build` finishing function on the generated `ClockErrorBoundLayoutBuilder`.
    ///
    /// Take the layout version number as a parameter, it is a u16 to ease casting of the earlier
    /// version of the `SHMHeader`.
    pub fn build(self, layout_version: ClockErrorBoundLayoutVersion) -> ClockErrorBound {
        // Build the specific version of the ClockErrorBound
        match layout_version {
            #[cfg(any(test, feature = "daemon"))]
            ClockErrorBoundLayoutVersion::V2 => {
                let ceb = self.build_internal();
                ClockErrorBound::V2(ClockErrorBoundV2::new(
                    ceb.as_of,
                    ceb.void_after,
                    ceb.bound_nsec,
                    ceb.disruption_marker,
                    ceb.max_drift_ppb,
                    ceb.clock_status,
                    ceb.clock_disruption_support_enabled,
                ))
            }
            ClockErrorBoundLayoutVersion::V3 => ClockErrorBound::V3(self.build_v3()),
        }
    }
}

#[cfg(any(test, feature = "daemon", feature = "test-utils"))]
#[derive(Copy, Clone)]
pub enum ClockErrorBoundLayoutVersion {
    #[cfg(any(test, feature = "daemon"))]
    V2,
    V3,
}

#[cfg(any(test, feature = "daemon", feature = "test-utils"))]
impl From<ClockErrorBoundLayoutVersion> for u16 {
    fn from(value: ClockErrorBoundLayoutVersion) -> Self {
        match value {
            #[cfg(any(test, feature = "daemon"))]
            ClockErrorBoundLayoutVersion::V2 => 2,
            ClockErrorBoundLayoutVersion::V3 => 3,
        }
    }
}

/// Error condition returned by all low-level ClockBound APIs.
///
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ShmError {
    /// A system call failed.
    /// Variant includes the Errno struct with error details, and an indication on the origin of
    /// the system call that error'ed.
    SyscallError(String, Errno),

    /// The shared memory segment is not initialized.
    SegmentNotInitialized(String),

    /// The shared memory segment is initialized but malformed.
    SegmentMalformed(String),

    /// The shared memory segment version is not supported.
    SegmentVersionNotSupported(String),
}

impl fmt::Display for ShmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ShmError::SyscallError(msg, errno) => {
                write!(f, "Errno: {errno:?} Details: {msg}")
            }
            ShmError::SegmentNotInitialized(msg) => {
                write!(f, "The shared memory segment is not initialized [{msg}].")
            }
            ShmError::SegmentMalformed(msg) => {
                write!(
                    f,
                    "The shared memory segment is initialized but malformed [{msg}]."
                )
            }
            ShmError::SegmentVersionNotSupported(msg) => {
                write!(
                    f,
                    "The shared memory segment version is not supported [{msg}]."
                )
            }
        }
    }
}

impl Error for ShmError {}

/// The status of the clock, which says whether a [`TimeWindow`] can be trusted.
///
/// The statuses are mutually exclusive. A [`TimeWindow`] only contains true time when the status
/// is [`Synchronized`](ClockStatus::Synchronized) or [`FreeRunning`](ClockStatus::FreeRunning).
/// Check the status on every read, with a `match` that handles every variant.
///
/// The enum is `repr(i32)`: it is a field of the ClockBound shared memory segment, and an explicit
/// representation keeps the layout the same for C code compiled with specific flags.
///
/// # Examples
///
/// ```
/// use clock_bound::ClockStatus;
///
/// fn can_trust(status: ClockStatus) -> bool {
///     match status {
///         ClockStatus::Synchronized | ClockStatus::FreeRunning => true,
///         ClockStatus::Unknown | ClockStatus::Disrupted => false,
///     }
/// }
///
/// assert!(can_trust(ClockStatus::Synchronized));
/// assert!(!can_trust(ClockStatus::Disrupted));
/// ```
#[repr(i32)]
#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum ClockStatus {
    /// The status of the clock is unknown.
    ///
    /// Error-bounded timestamps should not be trusted. This is also reported when the daemon has
    /// not updated its segment for longer than the validity horizon it publishes.
    Unknown = 0,

    /// The clock is kept accurate by the synchronization daemon.
    ///
    /// Error-bounded timestamps can be trusted.
    Synchronized = 1,

    /// The clock is free running and not updated by the synchronization daemon.
    ///
    /// Error-bounded timestamps can be trusted. The bound grows with time to cover the drift of
    /// the oscillator.
    FreeRunning = 2,

    /// The clock has been disrupted and the accuracy of time cannot be bounded.
    ///
    /// Error-bounded timestamps should not be trusted. This happens when the VMClock reports an
    /// event such as a live migration that the daemon has not recovered from yet.
    Disrupted = 3,
}

/// Structure that holds the `ClockErrorBound` data captured at a specific point in time and valid
/// until a subsequent point in time.
///
/// This is the layout the daemon writes for ClockBound 2.x clients. The ClockBound 3 client does
/// not read it: `ShmReader` only decodes `ClockErrorBoundV3`.
///
/// Note that the timestamps in between which this `ClockErrorBound` data is valid are captured using
/// a `CLOCK_MONOTONIC_COARSE` clock. The monotonic clock id is required to correctly measure the
/// duration during which clock drift possibly accrues, and avoid events when the clock is set,
/// smeared or affected by leap seconds.
///
/// The structure is shared across the Shared Memory segment and has a C representation to enforce
/// this specific layout.
#[cfg(any(test, feature = "daemon"))]
#[repr(C)]
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct ClockErrorBoundV2 {
    /// The `CLOCK_MONOTONIC_COARSE` timestamp recorded when the bound on clock error was
    /// calculated. The current implementation relies on Chrony tracking data, which accounts for
    /// the dispersion between the last clock processing event, and the reading of tracking data.
    as_of: TimeSpec,

    /// The `CLOCK_MONOTONIC_COARSE` timestamp beyond which the bound on clock error should not be
    /// trusted. This is a useful signal that the communication with the synchronization daemon is
    /// has failed, for example.
    void_after: TimeSpec,

    /// An absolute upper bound on the accuracy of the `CLOCK_REALTIME` clock with regards to true
    /// time at the instant represented by `as_of`.
    bound_nsec: i64,

    /// Disruption marker.
    ///
    /// This value is incremented (by an unspecified delta) each time the clock has been disrupted.
    /// This count value is specific to a particular VM/EC2 instance.
    disruption_marker: u64,

    /// Maximum drift rate of the clock between updates of the synchronization daemon. The value
    /// stored in `bound_nsec` should increase by the following to account for the clock drift
    /// since `bound_nsec` was computed:
    /// `bound_nsec += max_drift_ppb * (now - as_of)`
    max_drift_ppb: u32,

    /// The synchronization daemon status indicates whether the daemon is synchronized,
    /// free-running, etc.
    clock_status: ClockStatus,

    /// Clock disruption support enabled flag.
    ///
    /// This indicates whether or not the ClockBound daemon was started with a
    /// configuration that supports detecting clock disruptions.
    clock_disruption_support_enabled: bool,

    /// Padding.
    _padding: [u8; 7],
}

#[cfg(any(test, feature = "daemon"))]
impl ClockErrorBoundV2 {
    /// Create a new `ClockErrorBound` struct.
    pub fn new(
        as_of: TimeSpec,
        void_after: TimeSpec,
        bound_nsec: i64,
        disruption_marker: u64,
        max_drift_ppb: u32,
        clock_status: ClockStatus,
        clock_disruption_support_enabled: bool,
    ) -> ClockErrorBoundV2 {
        ClockErrorBoundV2 {
            as_of,
            void_after,
            bound_nsec,
            disruption_marker,
            max_drift_ppb,
            clock_status,
            clock_disruption_support_enabled,
            _padding: [0u8; 7],
        }
    }
}

/// Structure that holds the `ClockErrorBound` data captured at a specific point in time and valid
/// until a subsequent point in time.
///
/// The `ClockErrorBound` structure supports calculating the actual bound on clock error at any time,
/// using its `now()` method. The internal fields are not meant to be accessed directly.
///
/// Note that this version of the layout allow to not use the OS system clock to retrieve the
/// current time or grow the clock error bound.
///
/// The structure is shared across the Shared Memory segment and has a C representation to enforce
/// this specific layout.
#[repr(C)]
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct ClockErrorBoundV3 {
    /// TSC counter value identifying this clock update.
    ///
    /// The TSC counter timestamp marking the time the clock and the clock error bound where
    /// updated last. It represents the same instant as `as_of`.
    as_of_tsc: u64,

    /// Timestamp of this clock update.
    ///
    /// The nanosecond resolution timestamp marking the time the clock and the clock error bound
    /// where updated last. This timestamp is derived from `as_of_tsc`.
    as_of: TimeSpec,

    /// Time after which this clock update is void.
    ///
    /// The nanosecond timestamp beyond which the bound on clock error should not be trusted. This
    /// is a useful signal that the communication with the synchronization daemon is has failed,
    /// for example.
    void_after: TimeSpec,

    /// Oscillator period estimate.
    ///
    /// The period of the oscillator in seconds per tick as a scaled fraction:
    /// `period = period_frac / 2^(64 + period_shift)`.
    period_frac: u64,

    /// Oscillator period estimate error.
    ///
    /// The error on the period estimate as a dimensionless ratio.
    /// The relative error `period_max_error / period` is similar to what the V2 layout folds into
    /// `max_drift_ppb`, but as a scaled fraction:
    /// `period_err = period_err_frac / 2^(64 + period_err_shift)`.
    /// A client grows the bound by `elapsed × period_err`, exactly as it does with `max_drift_ppb`.
    /// The value is always within [0, 1), or not written.
    period_err_frac: u64,

    /// Clock Error Bound
    ///
    /// An absolute upper bound on the accuracy of the feed-forward synchronization clock with
    /// regards to true time at the instant represented by `as_of` and `as_of_tsc`.
    bound_nsec: i64,

    /// Disruption marker.
    ///
    /// This value is incremented (by an unspecified delta) each time the clock has been disrupted.
    /// This count value is specific to a particular VM/EC2 instance.
    disruption_marker: u64,

    /// Maximum drift rate in part-per-billion.
    ///
    /// Maximum drift rate of the clock between updates of the synchronization daemon. The value
    /// stored in `bound_nsec` should increase by the following to account for the clock drift
    /// since `bound_nsec` was computed:
    /// `bound_nsec += max_drift_ppb * (now - as_of)`
    max_drift_ppb: u32,

    /// Clock status.
    ///
    /// The synchronization daemon status indicates whether the daemon is synchronized,
    /// free-running, etc.
    clock_status: ClockStatus,

    /// Clock disruption support enabled flag.
    ///
    /// This indicates whether or not the ClockBound daemon was started with a
    /// configuration that supports detecting clock disruptions.
    clock_disruption_support_enabled: bool,

    /// Period shift
    ///
    /// The scaling of `period_frac`: the number of extra bits, beyond 64, the fraction is shifted
    /// by so that a small period keeps its significant digits (see `PeriodFrac`).
    period_shift: u8,

    /// Period error shift
    ///
    /// The scaling of `period_err_frac`: the number of extra bits, beyond 64, the fraction is shifted
    /// by so that a small value keeps its significant digits (see `PeriodFrac`).
    period_err_shift: u8,

    /// Padding.
    _padding: [u8; 5],
}

impl ClockErrorBoundV3 {
    /// Create a new `ClockErrorBound` struct.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        as_of_tsc: u64,
        as_of: TimeSpec,
        void_after: TimeSpec,
        period: f64,
        period_err: f64,
        bound_nsec: i64,
        disruption_marker: u64,
        max_drift_ppb: u32,
        clock_status: ClockStatus,
        clock_disruption_support_enabled: bool,
    ) -> ClockErrorBoundV3 {
        // Convert period and period_err into u64 representation
        let p_frac = PeriodFrac::from(period);
        let p_err_frac = PeriodFrac::from(period_err);

        ClockErrorBoundV3 {
            as_of_tsc,
            as_of,
            void_after,
            period_frac: p_frac.frac,
            period_err_frac: p_err_frac.frac,
            bound_nsec,
            disruption_marker,
            max_drift_ppb,
            clock_status,
            clock_disruption_support_enabled,
            period_shift: p_frac.shift,
            period_err_shift: p_err_frac.shift,
            _padding: [0u8; 5],
        }
    }

    /// Get the timestamp of this clock update.
    pub fn as_of(&self) -> TimeSpec {
        self.as_of
    }

    /// Get the time after which this clock update is void.
    pub fn void_after(&self) -> TimeSpec {
        self.void_after
    }

    /// Get the bound on clock error at `as_of`, in nanoseconds.
    pub fn bound_nsec(&self) -> i64 {
        self.bound_nsec
    }

    /// Get the maximum drift rate of the clock, in parts per billion.
    pub fn max_drift_ppb(&self) -> u32 {
        self.max_drift_ppb
    }

    /// Get the clock status written by the daemon.
    pub fn clock_status(&self) -> ClockStatus {
        self.clock_status
    }

    /// Get the disruption marker.
    pub fn disruption_marker(&self) -> u64 {
        self.disruption_marker
    }

    /// Get whether the daemon was started with clock disruption support.
    pub fn clock_disruption_support_enabled(&self) -> bool {
        self.clock_disruption_support_enabled
    }

    /// Get the counter value identifying this clock update, the same instant as `as_of`.
    pub(crate) fn as_of_counter(&self) -> u64 {
        self.as_of_tsc
    }

    /// Get the oscillator period as a floating point value in seconds.
    pub(crate) fn period(&self) -> f64 {
        f64::from(PeriodFrac {
            frac: self.period_frac,
            shift: self.period_shift,
        })
    }

    /// Get the oscillator period error as a floating point value, a dimensionless ratio.
    pub(crate) fn period_err(&self) -> f64 {
        f64::from(PeriodFrac {
            frac: self.period_err_frac,
            shift: self.period_err_shift,
        })
    }

    #[allow(clippy::cast_precision_loss)]
    #[allow(clippy::cast_possible_truncation)]
    fn compute_bound_at_tsc(&self, now_tsc: u64) -> Result<TimeWindow, ShmError> {
        // Sanity checks:
        // - `now()` should operate on a consistent snapshot of the shared memory segment, and
        //   causality between mono and as_of should be enforced.
        // - a extremely high value of the `max_drift_ppb` is a sign of something going wrong
        if self.max_drift_ppb >= 1_000_000_000 {
            return Err(ShmError::SegmentMalformed(format!(
                "max_drift_ppb too large: [{}]",
                self.max_drift_ppb,
            )));
        }

        // Compute the number of TSC cycles between now and the instant the ff-sync clock was
        // updated last. This is computed of a TSC value stored in the snapshot, hence this
        // duration should never be negative.
        let duration_tsc = now_tsc.saturating_sub(self.as_of_tsc);
        let duration = duration_tsc as f64 * self.period();
        let duration_nsec = duration_tsc as f64 * self.period() * NANOS_PER_SECOND;

        // Convert the TSC timestamp into seconds with a linear projection.
        let now = TimeSpec::nanoseconds(
            self.as_of.tv_nsec()
                + NANOS_PER_SECOND as i64 * self.as_of.tv_sec()
                + duration_nsec as i64,
        );

        // Similarly, need to grow the bound on the clock error since the last update.
        //
        // First, amount for the underlying oscillator drifts (possibly at a worse
        // possible rate) in between consecutive clock adjustments.
        let oscillator_err_nsec = duration * f64::from(self.max_drift_ppb);
        // And take into account the fact that the ff-sync period is an estimate (polluted by
        // measurement noise): `period_err` is its relative error.
        let p_estimate_err_nsec = duration_nsec * self.period_err();

        let updated_bound = TimeSpec::nanoseconds(
            (self.bound_nsec as f64 + oscillator_err_nsec + p_estimate_err_nsec) as i64,
        );

        // Build the (earliest, latest) interval within which true time exists.
        let earliest = now - updated_bound;
        let latest = now + updated_bound;

        // If the ClockErrorBound data has not been updated "recently", the status of the clock
        // cannot be guaranteed. Things are ambiguous, the synchronization daemon may be dead, or
        // its interaction with the clockbound daemon is broken, or ... In any case, we signal the
        // caller that guarantees are gone. We could return an Err here, but choosing to leverage
        // ClockStatus instead, and putting the responsibility on the caller to check the clock
        // status value being returned.
        let clock_status = match self.clock_status {
            // If the status in the shared memory segment is Unknown or Disrupted, returns that
            // status.
            ClockStatus::Unknown | ClockStatus::Disrupted => self.clock_status,

            // If the status is Synchronized or FreeRunning, the expectation from the client is
            // that the data is useable. However, if the clockbound daemon died or has not update
            // the shared memory segment in a while, the status written to the shared memory
            // segment may not be reliable anymore.
            ClockStatus::Synchronized | ClockStatus::FreeRunning => {
                if now > self.void_after {
                    // The last update is old and beyond the horizon defined by the daemon, no
                    // guarantee is provided anymore, hence report Unknown status.
                    ClockStatus::Unknown
                } else if now > self.as_of + FREE_RUNNING_GRACE_PERIOD {
                    // The last update is too old to be trusted to be synchronized, reports Free
                    // Running status.
                    ClockStatus::FreeRunning
                } else {
                    // The last update is recent enough, hence report it
                    self.clock_status
                }
            }
        };

        Ok(TimeWindow::new(earliest, latest, clock_status))
    }

    /// Compute `now()`, and also return the counter value it was computed at.
    pub fn now_with_counter(&self) -> Result<TimeWindowWithCounter, ShmError> {
        let counter = read_timestamp_counter_begin();
        Ok(TimeWindowWithCounter {
            time_window: self.compute_bound_at_tsc(counter)?,
            counter,
        })
    }
}

/// The result of [`ClockErrorBoundV3::now_with_counter`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeWindowWithCounter {
    /// The interval and status `now()` computes at `counter`.
    pub time_window: TimeWindow,
    /// The counter value.
    pub counter: u64,
}

/// A value in `[0, 1)` — a period in seconds per tick, or a relative error — as a scaled fraction
/// `frac / 2^(64 + shift)`, the shift chosen so that a small value keeps its significant digits.
struct PeriodFrac {
    frac: u64,
    shift: u8,
}

impl PeriodFrac {
    /// Calculate the multiplication factor to maximize the number of significant digits when
    /// converting the period from a floating point to an integer representation.
    ///
    /// # Panic:
    /// Panic if the period passed is larger that 1 second.
    ///
    #[allow(clippy::cast_precision_loss)]
    #[allow(clippy::cast_possible_truncation)]
    #[allow(clippy::cast_sign_loss)]
    fn calculate_frac_shift(period: f64) -> u8 {
        // 1HZ and slower should not be seen.
        assert!(
            period < 1.0,
            "Cannot convert period larger than 1 second: {period}"
        );

        // Protects against the case where a zero period is passed in.
        if period == 0_f64 {
            return 0_u8;
        }
        let freq: u64 = (1.0 / period) as u64;
        // Cast: at most 64 zeros in a u64, hence can never go over u8::MAX.
        (64 - freq.leading_zeros() - 1) as u8
    }
}

impl From<f64> for PeriodFrac {
    #[allow(clippy::cast_precision_loss)]
    #[allow(clippy::cast_possible_truncation)]
    #[allow(clippy::cast_sign_loss)]
    fn from(value: f64) -> Self {
        let shift = PeriodFrac::calculate_frac_shift(value);
        // Cast: 64 + 255 unsigned does fit into a i32 without risk of sign error
        let scale = 64 + i32::from(shift);
        let frac = (value * 2_f64.powi(scale)) as u64;
        PeriodFrac { frac, shift }
    }
}

impl From<PeriodFrac> for f64 {
    #[allow(clippy::cast_precision_loss)]
    #[allow(clippy::cast_possible_truncation)]
    fn from(value: PeriodFrac) -> Self {
        let denominator = 2_f64.powi(64 + i32::from(value.shift));
        (value.frac as f64) / denominator
    }
}

#[cfg(test)]
mod t_lib {
    use super::*;

    #[test]
    fn test_ceb_v3_new() {
        let ceb = ClockErrorBoundV3::new(
            1000,                      // as_of_tsc
            TimeSpec::new(1, 0),       // as_of
            TimeSpec::new(10, 0),      // void_after
            1e-9,                      // period
            1e-12,                     // period_err
            5000,                      // bound_nsec
            42,                        // disruption_marker
            1000,                      // max_drift_ppb
            ClockStatus::Synchronized, // clock_status
            true,                      // clock_disruption_support_enabled
        );

        assert_eq!(ceb.as_of_tsc, 1000);
        assert_eq!(ceb.as_of, TimeSpec::new(1, 0));
        assert_eq!(ceb.void_after, TimeSpec::new(10, 0));
        assert_eq!(ceb.bound_nsec, 5000);
        assert_eq!(ceb.disruption_marker, 42);
        assert_eq!(ceb.max_drift_ppb, 1000);
        assert_eq!(ceb.clock_status, ClockStatus::Synchronized);
        assert_eq!(ceb.clock_disruption_support_enabled, true);

        // Test period conversion
        let period = ceb.period();
        assert!((period - 1e-9).abs() < 1e-15);

        let period_err = ceb.period_err();
        assert!((period_err - 1e-12).abs() < 1e-18);
    }

    #[test]
    fn test_ceb_v3_period_conversion() {
        let ceb = ClockErrorBoundV3::new(
            0,
            TimeSpec::new(0, 0),
            TimeSpec::new(10, 0),
            2.5e-9, // 400 MHz
            1e-11,
            1000,
            0,
            1000,
            ClockStatus::Synchronized,
            true,
        );

        let period = ceb.period();
        let relative_error = (period - 2.5e-9).abs() / 2.5e-9;
        assert!(relative_error < 1e-10);

        let period_err = ceb.period_err();
        let relative_error = (period_err - 1e-11).abs() / 1e-11;
        assert!(relative_error < 1e-10);
    }

    #[test]
    fn test_v3_compute_bound_at_tsc_synchronized_status() {
        // Create a V3 CEB with known values
        let ceb = ClockErrorBoundV3::new(
            1_000_000_000,         // as_of_tsc (1 billion cycles)
            TimeSpec::new(1, 0),   // as_of = 1 second
            TimeSpec::new(100, 0), // void_after = 100 seconds
            1e-9,                  // period = 1 ns (1 GHz clock)
            1e-12,                 // period_err = 1ps
            10_000,                // bound_nsec = 10 microseconds
            0,                     // disruption_marker
            1000,                  // max_drift_ppb = 1 ppm
            ClockStatus::Synchronized,
            true,
        );

        // Simulate reading TSC 2 seconds later (2 billion more cycles at 1 GHz)
        let now_tsc = 3_500_000_000;

        let result = ceb.compute_bound_at_tsc(now_tsc).expect("Should succeed");

        // Expected time: as_of + 2 seconds = 3 seconds
        assert_eq!(result.earliest().tv_sec(), 3); // approximately
        assert_eq!(result.latest().tv_sec(), 3); // approximately

        // Status should still be Synchronized (within grace period)
        assert_eq!(result.clock_status(), ClockStatus::Synchronized);
    }

    /// Assert that `as_of_counter()` returns the counter value a V3 layout was built with.
    #[test]
    fn test_ceb_v3_as_of_counter() {
        let ClockErrorBound::V3(ceb) = ClockErrorBoundGeneric::builder()
            .as_of_tsc(3_847_592_014_882)
            .build(ClockErrorBoundLayoutVersion::V3)
        else {
            panic!("expected a V3 layout");
        };

        assert_eq!(ceb.as_of_counter(), 3_847_592_014_882);
    }

    /// Assert that `now_with_counter()` returns a counter value read during the call, and the
    /// interval and status `now()` computes at that counter value.
    #[test]
    fn ceb_v3_now_with_counter_returns_the_counter_it_computes_at() {
        let ceb = ClockErrorBoundV3::new(
            0,                     // as_of_tsc
            TimeSpec::new(1, 0),   // as_of
            TimeSpec::new(100, 0), // void_after
            1e-9,                  // period = 1 ns (1 GHz clock)
            1e-6,                  // period_err = 1 ppm, relative
            10_000,                // bound_nsec = 10 µs
            0,                     // disruption_marker
            2_000,                 // max_drift_ppb = 2 ppm
            ClockStatus::Synchronized,
            true,
        );

        let before = read_timestamp_counter_begin();
        let TimeWindowWithCounter {
            time_window,
            counter,
        } = ceb.now_with_counter().expect("Should succeed");
        let after = read_timestamp_counter_begin();

        assert!(
            before <= counter && counter <= after,
            "counter {counter} outside the counter reads around the call [{before}, {after}]"
        );
        assert_eq!(
            time_window,
            ceb.compute_bound_at_tsc(counter).expect("Should succeed")
        );
    }

    /// The V3 bound grows by both rates, to the nanosecond: the oscillator's worst-case drift
    /// (`max_drift_ppb`) and the period estimate's relative error (`period_err`), each times the
    /// elapsed time.
    #[test]
    fn test_ceb_v3_bound_grows_with_drift_and_period_error() {
        let ceb = ClockErrorBoundV3::new(
            0,                     // as_of_tsc
            TimeSpec::new(1, 0),   // as_of
            TimeSpec::new(100, 0), // void_after
            1e-9,                  // period = 1 ns (1 GHz clock)
            1e-6,                  // period_err = 1 ppm, relative
            10_000,                // bound_nsec = 10 µs
            0,                     // disruption_marker
            2_000,                 // max_drift_ppb = 2 ppm
            ClockStatus::Synchronized,
            true,
        );

        // 2 s later (2 billion ticks): drift 2 ppm × 2 s = 4 µs; period error 1 ppm × 2 s = 2 µs.
        let result = ceb
            .compute_bound_at_tsc(2_000_000_000)
            .expect("Should succeed");
        assert_eq!(
            result.earliest(),
            TimeSpec::new(3, 0) - TimeSpec::nanoseconds(16_000)
        );
        assert_eq!(
            result.latest(),
            TimeSpec::new(3, 0) + TimeSpec::nanoseconds(16_000)
        );
    }

    /// The V3 clock status at fixed counter values, 1 ns per tick from a sync at counter 0:
    /// synchronized for 60 s, free running after that, unknown past `void_after`, and a published
    /// `Disrupted` or `Unknown` kept.
    #[rstest::rstest]
    #[case::synchronized(ClockStatus::Synchronized, 59, ClockStatus::Synchronized)]
    #[case::free_running(ClockStatus::Synchronized, 61, ClockStatus::FreeRunning)]
    #[case::void(ClockStatus::Synchronized, 1001, ClockStatus::Unknown)]
    #[case::disrupted_kept(ClockStatus::Disrupted, 1001, ClockStatus::Disrupted)]
    #[case::unknown_kept(ClockStatus::Unknown, 0, ClockStatus::Unknown)]
    fn ceb_v3_status_at_counter(
        #[case] published: ClockStatus,
        #[case] seconds_after_sync: u64,
        #[case] expected: ClockStatus,
    ) {
        let ceb = ClockErrorBoundV3::new(
            0,                      // as_of_tsc
            TimeSpec::new(1, 0),    // as_of
            TimeSpec::new(1001, 0), // void_after = as_of + 1000 s
            1e-9,                   // period = 1 ns (1 GHz clock)
            1e-6,                   // period_err = 1 ppm, relative
            10_000,                 // bound_nsec = 10 µs
            0,                      // disruption_marker
            2_000,                  // max_drift_ppb = 2 ppm
            published,
            true,
        );

        let time_window = ceb
            .compute_bound_at_tsc(seconds_after_sync * 1_000_000_000)
            .expect("Should succeed");
        assert_eq!(
            time_window.clock_status(),
            expected,
            "published {published:?}, {seconds_after_sync} s after the sync"
        );
    }

    // Assert that typical TSC periods (1Hz to 10 GHz range) are converted into scaled integers
    // without a loss of precision.
    #[test]
    fn test_period_frac_conversion_typical_periods() {
        let periods = [1e-3, 1e-6, 1e-7, 1e-8, 1e-9, 2e-9, 5e-9, 1e-10];

        for &period in &periods {
            let frac = PeriodFrac::from(period);
            let result: f64 = f64::from(frac);
            assert!(result == period);
        }
    }

    // Assert atypical TSC periods are converted into scaled integers
    // with a minimum loss of precision.
    #[test]
    fn test_period_frac_conversion_edge_cases() {
        // Very small period (very high frequency)
        let small_period = 1e-25;
        let frac = PeriodFrac::from(small_period);
        let result: f64 = f64::from(frac);
        let relative_error = (result - small_period).abs() / small_period;
        assert!(relative_error < 1e-10);

        // Larger period (lower frequency)
        let large_period = 0.1;
        let frac = PeriodFrac::from(large_period);
        let result: f64 = f64::from(frac);
        let relative_error = (result - large_period).abs() / large_period;
        assert!(relative_error < 1e-10);
    }

    // Assert that the conversion panics on non-realistic frequencies.
    #[test]
    #[should_panic(expected = "Cannot convert period larger than 1 second")]
    fn test_period_frac_conversion_panci() {
        let large_period = 1.0;
        let _ = PeriodFrac::from(large_period);
    }

    #[test]
    fn test_calculate_frac_shift_typical() {
        // For a 1 GHz clock (period = 1e-9), frequency = 1e9
        // 1e9 in binary is about 30 bits, so shift should be around 29
        let period = 1e-9;
        let shift = PeriodFrac::calculate_frac_shift(period);
        assert!(shift >= 29 && shift <= 30, "shift = {}", shift);

        // For a 2.5 GHz clock (period = 4e-10), frequency = 2.5e9
        // 2.5e9 in binary is about 31 bits
        let period = 4e-10;
        let shift = PeriodFrac::calculate_frac_shift(period);
        assert!(shift >= 30 && shift <= 32, "shift = {}", shift);
    }

    #[test]
    fn test_calculate_frac_shift_zero() {
        // Zero period should return 0 (max of 0 and negative value)
        let period = 0.0;
        let shift = PeriodFrac::calculate_frac_shift(period);
        assert_eq!(shift, 0);
    }

    #[test]
    fn test_zero_period_frac_conversion() {
        // Test that zero period doesn't panic and gives reasonable result
        let period = 0.0;
        let frac = PeriodFrac::from(period);
        assert_eq!(frac.shift, 0);
        assert_eq!(frac.frac, 0);

        let result: f64 = f64::from(frac);
        assert_eq!(result, 0.0);
    }

    #[test]
    fn test_precision_maintained() {
        // Test that we maintain good precision across conversions
        let period = 2.718281828e-9; // Some arbitrary value
        let frac = PeriodFrac::from(period);
        let result: f64 = f64::from(frac);

        // Should maintain at least 10 significant digits
        let relative_error = (result - period).abs() / period;
        assert!(relative_error < 1e-10);
    }

    #[test]
    fn test_frac_representation_property() {
        // Test that the fixed-point representation makes sense
        let period = 1e-9;
        let frac = PeriodFrac::from(period);

        // frac should be non-zero for non-zero period
        assert!(frac.frac > 0);

        // shift should be reasonable (not 0 or 255)
        assert!(frac.shift > 0 && frac.shift < 64);
    }
}
