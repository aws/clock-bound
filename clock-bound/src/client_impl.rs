//! The [`Client`] and the [`TimeWindow`] it returns.
use crate::error::{NowError, OpenError, Segment};
use crate::shm;
use crate::shm::SHM_DEFAULT_PATH;
use crate::shm::ShmReader;
use crate::shm::{ClockErrorBoundV3, TimeWindowWithCounter};
use crate::vmclock::shm::VMCLOCK_DEFAULT_PATH;
use crate::vmclock::shm_reader::VMClockShmReader;
use nix::sys::time::TimeSpec;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// A client for the ClockBound daemon.
///
/// A `Client` reads the shared memory segment written by the ClockBound daemon, and, when the
/// daemon has clock disruption support enabled, the VMClock segment. [`Client::now`] returns the
/// current time as a [`TimeWindow`]: an interval that contains true time, and the [`ClockStatus`]
/// that says whether the interval can be trusted.
///
/// Opening a client maps the segments, so create one client and reuse it rather than opening a
/// new one for every read. Reading the time takes `&mut self` to enable a short-circuit optimization
/// for an unchanged shared memory segment. To read from several threads,
/// create one `Client` per thread.
///
/// The ClockBound daemon must be running. See the [crate documentation](crate) for the guarantee
/// the window provides.
///
/// # Examples
///
/// ```no_run
/// use clock_bound::{Client, ClockStatus};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let mut client = Client::new()?;
/// let window = client.now()?;
///
/// if matches!(window.clock_status(), ClockStatus::Synchronized | ClockStatus::FreeRunning) {
///     println!("earliest: {:?}", window.earliest());
///     println!("latest:   {:?}", window.latest());
/// }
/// # Ok(())
/// # }
/// ```
pub struct Client {
    clockbound_shm: ClockBoundSHM,
    vmclock_shm: VMClockSHM,
}

impl Client {
    /// Creates a [`Client`] that reads the shared memory segments at their default paths.
    ///
    /// The client accesses two shared memory segments: one written by the ClockBound daemon, at
    /// [`SHM_DEFAULT_PATH`](crate::SHM_DEFAULT_PATH), and one exposed by the VMClock device, at
    /// [`VMCLOCK_DEFAULT_PATH`](crate::VMCLOCK_DEFAULT_PATH). The VMClock segment is only opened
    /// if the daemon has clock disruption support enabled.
    ///
    /// # Errors
    /// Returns [`OpenError`] if the shared memory segments cannot be opened or accessed. The error
    /// kind is
    /// [`SegmentNotInitialized`](crate::OpenErrorKind::SegmentNotInitialized) if the ClockBound
    /// daemon is not running or has not initialized its segment yet.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use clock_bound::Client;
    ///
    /// # fn main() -> Result<(), clock_bound::OpenError> {
    /// let mut client = Client::new()?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn new() -> Result<Client, OpenError> {
        Self::new_with_path(SHM_DEFAULT_PATH)
    }

    /// Creates a [`Client`] that reads the ClockBound daemon segment at `clockbound_shm_path`.
    ///
    /// The VMClock segment is read from its default path,
    /// [`VMCLOCK_DEFAULT_PATH`](crate::VMCLOCK_DEFAULT_PATH). Use [`Client::new_with_paths`] to
    /// change both.
    ///
    /// # Errors
    /// Returns [`OpenError`] if the shared memory segments cannot be opened or accessed. See
    /// [`Client::new`].
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use clock_bound::Client;
    ///
    /// # fn main() -> Result<(), clock_bound::OpenError> {
    /// let mut client = Client::new_with_path("/var/run/clockbound/shm1")?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn new_with_path(clockbound_shm_path: &str) -> Result<Client, OpenError> {
        Self::new_with_paths(clockbound_shm_path, VMCLOCK_DEFAULT_PATH)
    }

    /// Creates a [`Client`] that reads the segments at the given paths.
    ///
    /// `vmclock_shm_path` is only opened if the daemon has clock disruption support enabled.
    ///
    /// # Errors
    /// Returns [`OpenError`] if the shared memory segments cannot be opened or accessed. This
    /// includes the ClockBound daemon being in the middle of updating or re-initializing its
    /// segment, reported as
    /// [`OpenErrorKind::SegmentNotInitialized`](crate::OpenErrorKind::SegmentNotInitialized):
    /// retrying later is expected to succeed.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use clock_bound::Client;
    ///
    /// # fn main() -> Result<(), clock_bound::OpenError> {
    /// let mut client = Client::new_with_paths("/var/run/clockbound/shm1", "/dev/vmclock0")?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn new_with_paths(
        clockbound_shm_path: &str,
        vmclock_shm_path: &str,
    ) -> Result<Client, OpenError> {
        // Create the clockbound shared memory accessor
        let mut clockbound_shm = ClockBoundSHM::new(clockbound_shm_path)?;

        // Read the segment to determine whether the daemon has been instructed to provide support
        // for clock disruption. If true, the VMClock will be accessed.
        let clock_disruption_support_enabled = clockbound_shm
            .initial_snapshot()?
            .clock_disruption_support_enabled();

        // Create the VMClock shared memory accessor
        let vmclock_shm = VMClockSHM::new(vmclock_shm_path, clock_disruption_support_enabled)?;

        Ok(Client {
            clockbound_shm,
            vmclock_shm,
        })
    }

    /// Reads the current time with a bound on its error, and the status of the clock.
    ///
    /// The [`ClockStatus`] in the window says whether it can be trusted. If the VMClock reports a
    /// disruption that the daemon has not recovered from, the status is
    /// [`Disrupted`](ClockStatus::Disrupted). If the daemon stopped updating its segment, the
    /// status degrades to [`FreeRunning`](ClockStatus::FreeRunning) and then
    /// [`Unknown`](ClockStatus::Unknown). Always check the status.
    ///
    /// # Errors
    /// Returns [`NowError`] if a consistent snapshot of the shared memory segments cannot be
    /// read, or if their content cannot be used. See [`NowErrorKind`](crate::NowErrorKind) for
    /// handling information.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use clock_bound::{Client, ClockStatus};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut client = Client::new()?;
    /// let window = client.now()?;
    ///
    /// match window.clock_status() {
    ///     ClockStatus::Synchronized | ClockStatus::FreeRunning => {
    ///         // true time is in `window.earliest()..=window.latest()`
    ///     }
    ///     ClockStatus::Unknown | ClockStatus::Disrupted => {
    ///         // do not rely on the window
    ///     }
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn now(&mut self) -> Result<TimeWindow, NowError> {
        // The very first thing to do is to read from the ClockBound shared memory segment, take a
        // snapshot to obtain the clock parameters and bound on error, and create a timestamp.
        let (cb_snap, cb_path) = self.clockbound_shm.snapshot()?;
        Ok(Self::time_from_snapshot(cb_snap, cb_path, &mut self.vmclock_shm)?.time_window)
    }

    /// The time window at the current counter value, with its counter value, and a copy of the
    /// snapshot of the ClockBound segment it was computed from.
    #[cfg(feature = "daemon")]
    pub(crate) fn now_with_snapshot(
        &mut self,
    ) -> Result<(TimeWindowWithCounter, ClockErrorBoundV3), NowError> {
        let (cb_snap, cb_path) = self.clockbound_shm.snapshot()?;
        let cb_snap = *cb_snap;
        let now = Self::time_from_snapshot(&cb_snap, cb_path, &mut self.vmclock_shm)?;
        Ok((now, cb_snap))
    }

    /// The time window at the current counter value, from the clock parameters in `cb_snap`.
    ///
    /// Fails with a [`NowError`] reporting a VMClock support mismatch if the client holds a VMClock
    /// reader while `cb_snap` has disruption support off, or the reverse. Sets the clock status to
    /// `Disrupted` if the VMClock disruption marker differs from `cb_snap`'s.
    fn time_from_snapshot(
        cb_snap: &ClockErrorBoundV3,
        cb_path: &Path,
        vmclock_shm: &mut VMClockSHM,
    ) -> Result<TimeWindowWithCounter, NowError> {
        let mut clock_bound_now_result = cb_snap
            .now_with_counter()
            .map_err(|error| NowError::from_shm(Segment::ClockBound, cb_path, error))?;

        // If SHM disruption support and VMClock does not match, error out
        //
        // This is truly unexpected. This logic is checked on init, as disruption support
        // should not change during the lifetime of an environment (it should not suddenly change
        // to being virtualized)
        let daemon_support_enabled = cb_snap.clock_disruption_support_enabled();
        if Self::is_vmclock_state_mismatch(
            vmclock_shm.vmclock_shm_reader.is_some(),
            daemon_support_enabled,
        )
        .is_some()
        {
            return Err(NowError::vmclock_support_mismatch(
                &vmclock_shm.vmclock_shm_path,
                daemon_support_enabled,
            ));
        }

        // Check whether the clock is disrupted. If the support to capture the clock disruption
        // signal has been explicitly disabled, there is nothing to do. Otherwise, and if the
        // VMClock shared memory is successfully read, this compares the value of the disruption
        // marker between the clockbound daemon and the VMClock. If these disagree, a disruption
        // has occurred, and the clockbound daemon has not recovered from it yet.
        let is_disrupted = vmclock_shm.is_disrupted(cb_snap.disruption_marker())?;

        // If the clock is disrupted, overwrite the status
        if is_disrupted {
            clock_bound_now_result.time_window.clock_status = ClockStatus::Disrupted;
        }

        Ok(clock_bound_now_result)
    }

    /// Returns `Some(reason)` if the client's VMClock reader state disagrees with the daemon's
    /// `clock_disruption_support_enabled` flag, and `None` if they agree.
    ///
    /// `Some` is unexpected. VMClock support is an immutable property of an environment, and the
    /// client decides whether to hold a VMClock reader from the daemon's flag at init. A mismatch
    /// indicates a bug either in client init or in the daemon's detection logic.
    fn is_vmclock_state_mismatch(
        has_vmclock_reader: bool,
        daemon_support_enabled: bool,
    ) -> Option<VMClockSupportMismatch> {
        match (has_vmclock_reader, daemon_support_enabled) {
            (false, true) => Some(VMClockSupportMismatch::DaemonEnabled),
            (true, false) => Some(VMClockSupportMismatch::DaemonDisabled),
            (true, true) | (false, false) => None,
        }
    }
}

/// Why the client's VMClock reader state disagrees with the daemon's disruption support flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VMClockSupportMismatch {
    /// The daemon enabled VMClock support, but the client holds no VMClock reader.
    DaemonEnabled,
    /// The daemon disabled VMClock support, but the client holds a VMClock reader.
    DaemonDisabled,
}

/// An interval that contains true time, and the status of the clock it was read from.
///
/// True time lies between `earliest` and `latest` when the [`ClockStatus`]
/// is [`Synchronized`](ClockStatus::Synchronized) or [`FreeRunning`](ClockStatus::FreeRunning).
/// With any other status the interval carries no guarantee.
///
/// This is the output of [`Client::now`]. The times are [`nix`] [`TimeSpec`] values, in UTC
///
/// # Examples
///
/// The width of the window is twice the clock error bound:
///
/// ```no_run
/// use clock_bound::Client;
/// use clock_bound::nix::sys::time::TimeValLike;
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let mut client = Client::new()?;
/// let window = client.now()?;
///
/// let width = window.latest() - window.earliest();
/// println!("the clock error bound is {} ns", width.num_nanoseconds() / 2);
/// # Ok(())
/// # }
/// ```
///
/// Two events are certainly ordered when their windows do not overlap:
///
/// ```no_run
/// # fn receive_time_window_from_other_host() -> clock_bound::TimeWindow {
/// #   let mut client = clock_bound::Client::new().unwrap();
/// #   client.now().unwrap()
/// # }
/// use clock_bound::Client;
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let mut client = Client::new()?;
/// let local_event = client.now()?;
/// let remote_event = receive_time_window_from_other_host();
///
/// if local_event.latest() < remote_event.earliest() {
///     println!("`local_event` certainly happened before `remote_event`");
/// } else if remote_event.latest() < local_event.earliest() {
///     println!("`remote_event` certainly happened before `local_event`");
/// } else {
///     // true time may be anywhere in the overlap
///     println!("the order of these two events is unknown");
/// }
/// # Ok(())
/// # }
///
/// ```
#[derive(PartialEq, Eq, Clone, Debug)]
pub struct TimeWindow {
    earliest: TimeSpec,
    latest: TimeSpec,
    clock_status: ClockStatus,
}

impl TimeWindow {
    /// Creates a [`TimeWindow`] from its parts.
    pub(crate) fn new(earliest: TimeSpec, latest: TimeSpec, clock_status: ClockStatus) -> Self {
        Self {
            earliest,
            latest,
            clock_status,
        }
    }

    /// The earliest time that true time can be.
    #[must_use]
    pub fn earliest(&self) -> TimeSpec {
        self.earliest
    }

    /// The latest time that true time can be.
    #[must_use]
    pub fn latest(&self) -> TimeSpec {
        self.latest
    }

    /// The status of the clock, which indicates whether the window can be trusted.
    #[must_use]
    pub fn clock_status(&self) -> ClockStatus {
        self.clock_status
    }
}

/// The status of the clock, which says whether a [`TimeWindow`] can be trusted.
///
/// The statuses are mutually exclusive. A [`TimeWindow`] only contains true time when the status
/// is [`Synchronized`](ClockStatus::Synchronized) or [`FreeRunning`](ClockStatus::FreeRunning).
/// Check the status on every read, with a `match` that handles every variant.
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
#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum ClockStatus {
    /// The status of the clock is unknown.
    ///
    /// Error-bounded timestamps should not be trusted. This is also reported when the daemon has
    /// not updated its segment for longer than the validity horizon it publishes.
    Unknown,
    /// The clock is kept accurate by the synchronization daemon.
    ///
    /// Error-bounded timestamps can be trusted.
    Synchronized,
    /// The clock is free running and not updated by the synchronization daemon.
    ///
    /// Error-bounded timestamps can be trusted. The bound grows with time to cover the drift of
    /// the oscillator.
    FreeRunning,
    /// The clock has been disrupted and the accuracy of time cannot be bounded.
    ///
    /// Error-bounded timestamps should not be trusted. This happens when the VMClock reports an
    /// event such as a live migration that the daemon has not recovered from yet.
    Disrupted,
}

impl From<shm::ClockStatus> for ClockStatus {
    fn from(status: shm::ClockStatus) -> Self {
        match status {
            shm::ClockStatus::Unknown => Self::Unknown,
            shm::ClockStatus::Synchronized => Self::Synchronized,
            shm::ClockStatus::FreeRunning => Self::FreeRunning,
            shm::ClockStatus::Disrupted => Self::Disrupted,
        }
    }
}
// Only tests write a client status into a segment.
#[cfg(test)]
impl From<ClockStatus> for shm::ClockStatus {
    fn from(status: ClockStatus) -> Self {
        match status {
            ClockStatus::Unknown => Self::Unknown,
            ClockStatus::Synchronized => Self::Synchronized,
            ClockStatus::FreeRunning => Self::FreeRunning,
            ClockStatus::Disrupted => Self::Disrupted,
        }
    }
}

/// `ClockBoundSHM` handles access to the shared memory segment populated by the ClockBound daemon.
struct ClockBoundSHM {
    path: PathBuf,
    clockbound_shm_reader: ShmReader,
}

impl ClockBoundSHM {
    /// Create a new [`ClockBoundSHM`] and open the shared memory segment for reading.
    ///
    /// # Errors
    /// Returns an [`OpenError`] if the segment does not exist, cannot be mapped, or its content is
    /// uninitialized, unparseable, or otherwise malformed.
    fn new(clockbound_shm_path: &str) -> Result<ClockBoundSHM, OpenError> {
        let path = Path::new(clockbound_shm_path);

        // A path holding a NUL byte cannot be passed to the OS.
        if path.as_os_str().as_bytes().contains(&0) {
            return Err(OpenError::invalid_path(Segment::ClockBound, path));
        }

        // Fail early if the provided shared memory path does not exist.
        if !path.exists() {
            return Err(OpenError::not_found(Segment::ClockBound, path));
        }

        let shm_reader = ShmReader::new(path)
            .map_err(|error| OpenError::from_shm(Segment::ClockBound, path, error))?;
        Ok(ClockBoundSHM {
            path: path.to_path_buf(),
            clockbound_shm_reader: shm_reader,
        })
    }

    /// Returns the first snapshot of the segment, taken when opening the client.
    ///
    /// # Errors
    /// Returns an [`OpenError`] if no consistent snapshot can be read, e.g. because the daemon
    /// kept updating the segment.
    fn initial_snapshot(&mut self) -> Result<&ClockErrorBoundV3, OpenError> {
        self.clockbound_shm_reader
            .snapshot()
            .map_err(|error| OpenError::from_snapshot(Segment::ClockBound, &self.path, error))
    }

    /// Returns a snapshot of the shared memory segment last populated by the ClockBound daemon,
    /// and the path of the segment.
    ///
    /// # Errors
    /// Returns a [`NowError`] if no consistent snapshot can be read.
    fn snapshot(&mut self) -> Result<(&ClockErrorBoundV3, &Path), NowError> {
        let snapshot = self
            .clockbound_shm_reader
            .snapshot()
            .map_err(|error| NowError::from_shm(Segment::ClockBound, &self.path, error))?;
        Ok((snapshot, &self.path))
    }
}

/// `VMClockSHM` handles access to the shared memory segment populated by the VMClock device.
struct VMClockSHM {
    vmclock_shm_path: PathBuf,
    vmclock_shm_reader: Option<VMClockShmReader>,
}

impl VMClockSHM {
    /// Create a new [`VMClockSHM`] and open the shared memory segment for reading, if needed.
    ///
    /// # Errors
    /// Returns an [`OpenError`] if clock disruption support is enabled and the segment does not
    /// exist, cannot be mapped, or is uninitialized, unparseable, or otherwise malformed.
    fn new(
        vmclock_shm_path: &str,
        clock_disruption_support_enabled: bool,
    ) -> Result<VMClockSHM, OpenError> {
        let path = Path::new(vmclock_shm_path);

        // Note that the support for clock disruption signal may be disabled on the ClockBound
        // daemon, in which case, no reader is created.
        let mut vmclock_shm_reader: Option<VMClockShmReader> = None;
        if clock_disruption_support_enabled {
            // Fail early if the provided shared memory path does not exist.
            if !path.exists() {
                return Err(OpenError::not_found(Segment::VMClock, path));
            }

            vmclock_shm_reader = Some(
                VMClockShmReader::new(vmclock_shm_path)
                    .map_err(|error| OpenError::from_shm(Segment::VMClock, path, error))?,
            );
        }

        Ok(VMClockSHM {
            vmclock_shm_path: path.to_path_buf(),
            vmclock_shm_reader,
        })
    }

    /// Take a snapshot of the VMClock shared memory segment and extract the disruption marker.
    ///
    /// Note that None is returned if no SHM reader is present.
    ///
    /// # Errors
    /// Returns a [`NowError`] if the content of the segment is uninitialized, unparseable, or
    /// otherwise malformed.
    fn disruption_marker(&mut self) -> Result<Option<u64>, NowError> {
        if let Some(ref mut vmclock_shm_reader) = self.vmclock_shm_reader {
            let snap = vmclock_shm_reader.snapshot().map_err(|error| {
                NowError::from_shm(Segment::VMClock, &self.vmclock_shm_path, error)
            })?;
            return Ok(Some(snap.disruption_marker));
        }

        // The clock disruption support is not enabled
        Ok(None)
    }

    /// Whether the VMClock disruption marker differs from the marker in the ClockBound
    /// daemon shared memory segment: a disruption the daemon has not recovered from yet.
    /// Always false when the clock disruption support is not enabled.
    ///
    /// # Errors
    /// Returns a [`NowError`] if the VMClock shared memory segment cannot be read.
    fn is_disrupted(&mut self, clockbound_disruption_marker: u64) -> Result<bool, NowError> {
        Ok(self
            .disruption_marker()?
            .is_some_and(|marker| marker != clockbound_disruption_marker))
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::shm::{ClockErrorBound, ShmWrite, ShmWriter};
    use crate::shm::{ClockErrorBoundGeneric, ClockErrorBoundLayoutVersion};
    use crate::vmclock::shm::{VMClockClockStatus, VMClockShmBody};
    use crate::vmclock::shm_writer::{VMClockShmWrite, VMClockShmWriter};
    use crate::{NowErrorKind, OpenErrorKind};

    use byteorder::{NativeEndian, WriteBytesExt};
    use nix::sys::time::TimeSpec;
    use std::fs::{File, OpenOptions};
    use std::io::Write;
    use std::path::Path;
    /// We make use of tempfile::NamedTempFile to ensure that
    /// local files that are created during a test get removed
    /// afterwards.
    use tempfile::NamedTempFile;

    // TODO: this macro is defined in more than one crate, and the code needs to be refactored to
    // remove duplication once most sections are implemented. For now, a bit of redundancy is ok to
    // avoid having to think about dependencies between crates.
    macro_rules! write_clockbound_memory_segment {
        ($file:ident,
         $magic_0:literal,
         $magic_1:literal,
         $segsize:literal,
         $version:literal,
         $generation:literal) => {
            // Build a default ClockErrorBound layout version 3
            let ceb = ClockErrorBoundGeneric::builder()
                .clock_disruption_support_enabled(true)
                .build(ClockErrorBoundLayoutVersion::V3);

            // Convert the ceb struct into a slice so we can write it all out, fairly magic.
            // Definitely needs the #[repr(C)] layout.
            let slice = unsafe {
                ::core::slice::from_raw_parts(
                    (&ceb as *const ClockErrorBound) as *const u8,
                    ::core::mem::size_of::<ClockErrorBound>(),
                )
            };

            $file
                .write_u32::<NativeEndian>($magic_0)
                .expect("Write failed magic_0");
            $file
                .write_u32::<NativeEndian>($magic_1)
                .expect("Write failed magic_1");
            $file
                .write_u32::<NativeEndian>($segsize)
                .expect("Write failed segsize");
            $file
                .write_u16::<NativeEndian>($version)
                .expect("Write failed version");
            $file
                .write_u16::<NativeEndian>($generation)
                .expect("Write failed generation");
            $file
                .write_all(slice)
                .expect("Write failed ClockErrorBound");
            $file.sync_all().expect("Sync to disk failed");
        };
    }

    macro_rules! vmclockshmbody {
        () => {
            VMClockShmBody {
                disruption_marker: 10,
                flags: 0_u64,
                _padding: [0x00, 0x00],
                clock_status: VMClockClockStatus::Unknown,
                leap_second_smearing_hint: 0,
                tai_offset_sec: 37_i16,
                leap_indicator: 0,
                counter_period_shift: 0,
                counter_value: 0,
                counter_period_frac_sec: 0,
                counter_period_esterror_rate_frac_sec: 0,
                counter_period_maxerror_rate_frac_sec: 0,
                time_sec: 0,
                time_frac_sec: 0,
                time_esterror_nanosec: 0,
                time_maxerror_nanosec: 0,
            }
        };
    }

    /// Test struct used to hold the expected fields in the VMClock shared memory segment.
    #[repr(C)]
    #[derive(Debug, Copy, Clone, PartialEq)]
    struct VMClockContent {
        magic: u32,
        size: u32,
        version: u16,
        counter_id: u8,
        time_type: u8,
        seq_count: u32,
        disruption_marker: u64,
        flags: u64,
        _padding: [u8; 2],
        clock_status: VMClockClockStatus,
        leap_second_smearing_hint: u8,
        tai_offset_sec: i16,
        leap_indicator: u8,
        counter_period_shift: u8,
        counter_value: u64,
        counter_period_frac_sec: u64,
        counter_period_esterror_rate_frac_sec: u64,
        counter_period_maxerror_rate_frac_sec: u64,
        time_sec: u64,
        time_frac_sec: u64,
        time_esterror_nanosec: u64,
        time_maxerror_nanosec: u64,
    }

    fn write_vmclock_content(file: &mut File, vmclock_content: &VMClockContent) {
        // Convert the VMClockShmBody struct into a slice so we can write it all out, fairly magic.
        // Definitely needs the #[repr(C)] layout.
        let slice = unsafe {
            ::core::slice::from_raw_parts(
                (vmclock_content as *const VMClockContent) as *const u8,
                ::core::mem::size_of::<VMClockContent>(),
            )
        };

        file.write_all(slice).expect("Write failed VMClockContent");
        file.sync_all().expect("Sync to disk failed");
    }

    /// Helper function to remove files created during unit tests.
    fn remove_file_or_directory(path: &str) {
        // Busy looping on deleting the previous file, good enough for unit test
        let p = Path::new(&path);
        while p.exists() {
            if p.is_dir() {
                std::fs::remove_dir_all(&path).expect("failed to remove file");
            } else {
                std::fs::remove_file(&path).expect("failed to remove file");
            }
        }
    }

    /// Assert that VMClock can be created successfully and the disruption marker is retrieved when
    /// clock_disruption_support_enabled is true and a valid file exists at the vmclock_shm_path.
    #[test]
    fn vmclock_now_with_clock_disruption_support_enabled_success() {
        let vmclock_shm_tempfile = NamedTempFile::new().expect("create vmclock file failed");
        let vmclock_shm_temppath = vmclock_shm_tempfile.into_temp_path();
        let vmclock_shm_path = vmclock_shm_temppath.to_str().unwrap();
        remove_file_or_directory(&vmclock_shm_path);

        // Create and write the VMClock memory segment.
        let vmclock_shm_body = vmclockshmbody!();
        let mut vmclock_shm_writer = VMClockShmWriter::new(Path::new(&vmclock_shm_path))
            .expect("Failed to create a VMClockShmWriter");
        vmclock_shm_writer.write(&vmclock_shm_body);

        // Create the VMClock, and assert that the creation was successful.
        let vmclock_new_result = VMClockSHM::new(&vmclock_shm_path, true);
        match vmclock_new_result {
            Ok(mut vmclock) => {
                // Assert that now() does not return an error.
                let marker_result = vmclock.disruption_marker();
                assert!(marker_result.is_ok());
                assert!(marker_result.unwrap() == Some(10_u64));
            }
            Err(_) => {
                assert!(false);
            }
        }
    }

    /// Assert that VMClock will fail to be created when clock_disruption_support_enabled is true
    /// and no file exists at the vmclock_shm_path.
    #[test]
    fn vmclock_now_with_clock_disruption_support_enabled_failure() {
        let vmclock_shm_tempfile = NamedTempFile::new().expect("create vmclock file failed");
        let vmclock_shm_temppath = vmclock_shm_tempfile.into_temp_path();
        let vmclock_shm_path = vmclock_shm_temppath.to_str().unwrap();
        remove_file_or_directory(&vmclock_shm_path);

        // Create the VMClock, and assert that the creation was successful.
        let vmclock_new_result = VMClockSHM::new(&vmclock_shm_path, true);
        assert!(vmclock_new_result.is_err());
    }

    /// Assert that VMClock can be created successfully when clock_disruption_support_enabled is
    /// false and no file exists at the vmclock_shm_path.
    #[test]
    fn vmclock_now_with_clock_disruption_support_not_enabled() {
        let vmclock_shm_tempfile = NamedTempFile::new().expect("create vmclock file failed");
        let vmclock_shm_temppath = vmclock_shm_tempfile.into_temp_path();
        let vmclock_shm_path = vmclock_shm_temppath.to_str().unwrap();
        remove_file_or_directory(&vmclock_shm_path);

        // Create the VMClock, and assert that the creation was successful.
        // There should be no error even though there is no file located at vmclock_shm_path.
        let vmclock_new_result = VMClockSHM::new(&vmclock_shm_path, false);
        match vmclock_new_result {
            Ok(mut vmclock) => {
                // Assert that now() does not return an error.
                let marker_result = vmclock.disruption_marker();
                assert!(marker_result.is_ok());
                assert!(marker_result.unwrap() == None)
            }
            Err(_) => {
                assert!(false);
            }
        }
    }

    #[test]
    fn new_with_path_does_not_exist() {
        let clockbound_shm_tempfile = NamedTempFile::new().expect("create clockbound file failed");
        let clockbound_shm_temppath = clockbound_shm_tempfile.into_temp_path();
        let clockbound_shm_path = clockbound_shm_temppath.to_str().unwrap();
        remove_file_or_directory(clockbound_shm_path);
        let Err(error) = Client::new_with_path(clockbound_shm_path) else {
            panic!("Client::new_with_path succeeded without a segment");
        };
        assert_eq!(error.kind(), OpenErrorKind::SegmentNotInitialized);
        assert_eq!(error.errno(), None);
        assert_eq!(
            error.to_string(),
            format!("ClockBound shm {clockbound_shm_path} not found")
        );
    }

    /// Assert that a client pointed at the V2 segment the daemon writes for ClockBound 2.x clients
    /// returns a version not supported error instead of crashing or decoding it.
    #[test]
    fn new_with_paths_rejects_v2_segment() {
        let cb_tempfile = NamedTempFile::new().expect("create clockbound file failed");
        let cb_temppath = cb_tempfile.into_temp_path();
        let cb_path = cb_temppath.to_str().unwrap();
        let vmclock_tempfile = NamedTempFile::new().expect("create vmclock file failed");
        let vmclock_temppath = vmclock_tempfile.into_temp_path();
        let vmclock_path = vmclock_temppath.to_str().unwrap();
        remove_file_or_directory(vmclock_path);

        let mut writer = ShmWriter::new(
            Path::new(cb_path),
            ClockErrorBoundLayoutVersion::V2,
            ClockErrorBoundLayoutVersion::V2,
        )
        .expect("create V2 writer");
        writer.write(
            &ClockErrorBoundGeneric::builder()
                .as_of(TimeSpec::new(1, 0))
                .build(ClockErrorBoundLayoutVersion::V2),
        );

        let Err(err) = Client::new_with_paths(cb_path, vmclock_path) else {
            panic!("expected a V2 segment to be refused");
        };
        assert_eq!(err.kind(), OpenErrorKind::SegmentVersionNotSupported);
    }

    /// Assert that the shared memory segment can be open, read and and closed. Only a sanity test.
    #[test]
    fn new_with_paths_sanity_check() {
        let clockbound_shm_tempfile = NamedTempFile::new().expect("create clockbound file failed");
        let clockbound_shm_temppath = clockbound_shm_tempfile.into_temp_path();
        let clockbound_shm_path = clockbound_shm_temppath.to_str().unwrap();
        let mut clockbound_shm_file = OpenOptions::new()
            .write(true)
            .open(clockbound_shm_path)
            .expect("open clockbound file failed");
        write_clockbound_memory_segment!(
            clockbound_shm_file,
            0x414D5A4E,
            0x43420200,
            800,
            0x0303,
            10
        );

        let vmclock_shm_tempfile = NamedTempFile::new().expect("create vmclock file failed");
        let vmclock_shm_temppath = vmclock_shm_tempfile.into_temp_path();
        let vmclock_shm_path = vmclock_shm_temppath.to_str().unwrap();
        let mut vmclock_shm_file = OpenOptions::new()
            .write(true)
            .open(vmclock_shm_path)
            .expect("open vmclock file failed");
        let vmclock_content = VMClockContent {
            magic: 0x4B4C4356,
            size: 104_u32,
            version: 1_u16,
            counter_id: 1_u8,
            time_type: 0_u8,
            seq_count: 10_u32,
            disruption_marker: 888888_u64,
            flags: 0_u64,
            _padding: [0x00, 0x00],
            clock_status: VMClockClockStatus::Synchronized,
            leap_second_smearing_hint: 0_u8,
            tai_offset_sec: 0_i16,
            leap_indicator: 0_u8,
            counter_period_shift: 0_u8,
            counter_value: 123456_u64,
            counter_period_frac_sec: 0_u64,
            counter_period_esterror_rate_frac_sec: 0_u64,
            counter_period_maxerror_rate_frac_sec: 0_u64,
            time_sec: 0_u64,
            time_frac_sec: 0_u64,
            time_esterror_nanosec: 0_u64,
            time_maxerror_nanosec: 0_u64,
        };
        write_vmclock_content(&mut vmclock_shm_file, &vmclock_content);

        let mut clockbound = match Client::new_with_paths(clockbound_shm_path, vmclock_shm_path) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("{:?}", e);
                panic!("Client::new_with_paths() failed");
            }
        };

        let now_result = match clockbound.now() {
            Ok(result) => result,
            Err(e) => {
                eprintln!("{:?}", e);
                panic!("Client::now() failed");
            }
        };

        assert_eq!(now_result.clock_status(), ClockStatus::Disrupted);
    }

    #[test]
    fn new_with_paths_does_not_exist() {
        // Test both clockbound and vmclock files do not exist.
        let clockbound_shm_tempfile = NamedTempFile::new().expect("create clockbound file failed");
        let clockbound_shm_temppath = clockbound_shm_tempfile.into_temp_path();
        let clockbound_shm_path = clockbound_shm_temppath.to_str().unwrap();
        remove_file_or_directory(clockbound_shm_path);
        let vmclock_shm_tempfile = NamedTempFile::new().expect("create vmclock file failed");
        let vmclock_shm_temppath = vmclock_shm_tempfile.into_temp_path();
        let vmclock_shm_path = vmclock_shm_temppath.to_str().unwrap();
        remove_file_or_directory(vmclock_shm_path);
        let result = Client::new_with_paths(clockbound_shm_path, vmclock_shm_path);
        assert!(result.is_err());

        // Test clockbound file exists but vmclock file does not exist.
        let clockbound_shm_tempfile = NamedTempFile::new().expect("create clockbound file failed");
        let clockbound_shm_temppath = clockbound_shm_tempfile.into_temp_path();
        let clockbound_shm_path = clockbound_shm_temppath.to_str().unwrap();
        let mut clockbound_shm_file = OpenOptions::new()
            .write(true)
            .open(clockbound_shm_path)
            .expect("open clockbound file failed");
        write_clockbound_memory_segment!(
            clockbound_shm_file,
            0x414D5A4E,
            0x43420200,
            800,
            0x0303,
            10
        );
        let vmclock_shm_tempfile = NamedTempFile::new().expect("create vmclock file failed");
        let vmclock_shm_temppath = vmclock_shm_tempfile.into_temp_path();
        let vmclock_shm_path = vmclock_shm_temppath.to_str().unwrap();
        remove_file_or_directory(vmclock_shm_path);
        let Err(error) = Client::new_with_paths(clockbound_shm_path, vmclock_shm_path) else {
            panic!("Client::new_with_paths succeeded without the VMClock device");
        };
        assert_eq!(error.kind(), OpenErrorKind::SegmentNotInitialized);
        assert_eq!(
            error.to_string(),
            format!("VMClock shm {vmclock_shm_path} not found")
        );
        remove_file_or_directory(clockbound_shm_path);

        // Test clockbound file does not exist but vmclock file exists.
        let clockbound_shm_tempfile = NamedTempFile::new().expect("create clockbound file failed");
        let clockbound_shm_temppath = clockbound_shm_tempfile.into_temp_path();
        let clockbound_shm_path = clockbound_shm_temppath.to_str().unwrap();
        remove_file_or_directory(clockbound_shm_path);
        let vmclock_shm_tempfile = NamedTempFile::new().expect("create vmclock file failed");
        let vmclock_shm_temppath = vmclock_shm_tempfile.into_temp_path();
        let vmclock_shm_path = vmclock_shm_temppath.to_str().unwrap();
        let mut vmclock_shm_file = OpenOptions::new()
            .write(true)
            .open(vmclock_shm_path)
            .expect("open vmclock file failed");
        let vmclock_content = VMClockContent {
            magic: 0x4B4C4356,
            size: 104_u32,
            version: 1_u16,
            counter_id: 1_u8,
            time_type: 0_u8,
            seq_count: 10_u32,
            disruption_marker: 888888_u64,
            flags: 0_u64,
            _padding: [0x00, 0x00],
            clock_status: VMClockClockStatus::Synchronized,
            leap_second_smearing_hint: 0_u8,
            tai_offset_sec: 0_i16,
            leap_indicator: 0_u8,
            counter_period_shift: 0_u8,
            counter_value: 123456_u64,
            counter_period_frac_sec: 0_u64,
            counter_period_esterror_rate_frac_sec: 0_u64,
            counter_period_maxerror_rate_frac_sec: 0_u64,
            time_sec: 0_u64,
            time_frac_sec: 0_u64,
            time_esterror_nanosec: 0_u64,
            time_maxerror_nanosec: 0_u64,
        };
        write_vmclock_content(&mut vmclock_shm_file, &vmclock_content);

        let result = Client::new_with_paths(clockbound_shm_path, vmclock_shm_path);
        assert!(result.is_err());
    }

    /// Assert that the new() runs and returns with a Client if the default shared
    /// memory path exists, or with Error if shared memory segment does not exist.
    /// We avoid writing to the shared memory for the default shared memory segment path
    /// because it is possible actual clients are relying on the ClockBound data at this location.
    #[test]
    #[ignore = "can fail if daemon has run previously with root privs"]
    fn new_sanity_check() {
        let result = Client::new();
        if Path::new(SHM_DEFAULT_PATH).exists() {
            assert!(result.is_ok());
        } else {
            assert!(result.is_err());
        }
    }

    #[test]
    fn now_clock_error_bound_now_error() {
        let clockbound_shm_tempfile = NamedTempFile::new().expect("create clockbound file failed");
        let clockbound_shm_temppath = clockbound_shm_tempfile.into_temp_path();
        let clockbound_shm_path = clockbound_shm_temppath.to_str().unwrap();
        let mut clockbound_shm_file = OpenOptions::new()
            .write(true)
            .open(clockbound_shm_path)
            .expect("open clockbound file failed");
        write_clockbound_memory_segment!(
            clockbound_shm_file,
            0x414D5A4E,
            0x43420200,
            800,
            0x0303,
            10
        );

        let vmclock_shm_tempfile = NamedTempFile::new().expect("create vmclock file failed");
        let vmclock_shm_temppath = vmclock_shm_tempfile.into_temp_path();
        let vmclock_shm_path = vmclock_shm_temppath.to_str().unwrap();
        let mut vmclock_shm_file = OpenOptions::new()
            .write(true)
            .open(vmclock_shm_path)
            .expect("open vmclock file failed");
        let vmclock_content = VMClockContent {
            magic: 0x4B4C4356,
            size: 104_u32,
            version: 1_u16,
            counter_id: 1_u8,
            time_type: 0_u8,
            seq_count: 10_u32,
            disruption_marker: 888888_u64,
            flags: 0_u64,
            _padding: [0x00, 0x00],
            clock_status: VMClockClockStatus::Synchronized,
            leap_second_smearing_hint: 0_u8,
            tai_offset_sec: 0_i16,
            leap_indicator: 0_u8,
            counter_period_shift: 0_u8,
            counter_value: 123456_u64,
            counter_period_frac_sec: 0_u64,
            counter_period_esterror_rate_frac_sec: 0_u64,
            counter_period_maxerror_rate_frac_sec: 0_u64,
            time_sec: 0_u64,
            time_frac_sec: 0_u64,
            time_esterror_nanosec: 0_u64,
            time_maxerror_nanosec: 0_u64,
        };
        write_vmclock_content(&mut vmclock_shm_file, &vmclock_content);

        let mut writer = ShmWriter::new(
            Path::new(clockbound_shm_path),
            ClockErrorBoundLayoutVersion::V3,
            ClockErrorBoundLayoutVersion::V3,
        )
        .expect("Failed to create a writer");

        let ceb = ClockErrorBoundGeneric::builder().build(ClockErrorBoundLayoutVersion::V3);
        writer.write(&ceb);

        let mut clockbound = match Client::new_with_paths(clockbound_shm_path, vmclock_shm_path) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("{:?}", e);
                panic!("Client::new_with_paths() failed");
            }
        };

        // Validate now() has a Result with a successful value.
        let now_result = clockbound.now();
        assert!(now_result.is_ok());

        // Write out data with a extremely high max_drift_ppb value so that
        // the client will have an error when calling now().
        let ceb = ClockErrorBoundGeneric::builder()
            .as_of(TimeSpec::new(100, 0))
            .void_after(TimeSpec::new(10, 0))
            .max_drift_ppb(1_000_000_000)
            .clock_status(shm::ClockStatus::Synchronized)
            .clock_disruption_support_enabled(true)
            .build(ClockErrorBoundLayoutVersion::V3);
        writer.write(&ceb);

        // Validate now has Result with an error.
        let now_result = clockbound.now();
        assert!(now_result.is_err());
    }

    /// Build a layout V3 `ClockErrorBound` readable by the current `ShmReader`.
    fn ceb_v3(clock_disruption_support_enabled: bool, disruption_marker: u64) -> ClockErrorBound {
        ClockErrorBoundGeneric::builder()
            .as_of(TimeSpec::new(100, 0))
            .void_after(TimeSpec::new(200, 0))
            .clock_status(shm::ClockStatus::Synchronized)
            .disruption_marker(disruption_marker)
            .clock_disruption_support_enabled(clock_disruption_support_enabled)
            .build(ClockErrorBoundLayoutVersion::V3)
    }

    /// Create a layout V3 ClockBound segment at `path` and write `ceb` to it.
    fn clockbound_segment(path: &str, ceb: &ClockErrorBound) -> ShmWriter {
        let mut writer = ShmWriter::new(
            Path::new(path),
            ClockErrorBoundLayoutVersion::V3,
            ClockErrorBoundLayoutVersion::V3,
        )
        .expect("Failed to create a ShmWriter");
        writer.write(ceb);
        writer
    }

    /// Create a VMClock segment at `path` carrying `disruption_marker`.
    fn vmclock_segment(path: &str, disruption_marker: u64) -> VMClockShmWriter {
        remove_file_or_directory(path);
        let body = VMClockShmBody {
            disruption_marker,
            ..vmclockshmbody!()
        };
        let mut writer =
            VMClockShmWriter::new(Path::new(path)).expect("Failed to create a VMClockShmWriter");
        writer.write(&body);
        writer
    }

    /// The helper flags both directions of disagreement and nothing else.
    #[test]
    fn is_vmclock_state_mismatch_truth_table() {
        let cases = [
            (true, true, None),
            (false, false, None),
            (false, true, Some(VMClockSupportMismatch::DaemonEnabled)),
            (true, false, Some(VMClockSupportMismatch::DaemonDisabled)),
        ];
        for (has_vmclock_reader, daemon_support_enabled, expected) in cases {
            assert_eq!(
                Client::is_vmclock_state_mismatch(has_vmclock_reader, daemon_support_enabled),
                expected,
                "has_vmclock_reader={has_vmclock_reader}, daemon_support_enabled={daemon_support_enabled}"
            );
        }
    }

    /// A client holding a VMClock reader errors if the daemon later reports disruption support as
    /// disabled, and the error names the VMClock segment path.
    #[test]
    fn now_errors_when_daemon_disables_vmclock_support() {
        let cb_tempfile = NamedTempFile::new().expect("create clockbound file failed");
        let cb_temppath = cb_tempfile.into_temp_path();
        let cb_path = cb_temppath.to_str().unwrap();
        let vmclock_tempfile = NamedTempFile::new().expect("create vmclock file failed");
        let vmclock_temppath = vmclock_tempfile.into_temp_path();
        let vmclock_path = vmclock_temppath.to_str().unwrap();

        let mut cb_writer = clockbound_segment(cb_path, &ceb_v3(true, 1));
        // Different markers: before the mismatch check existed, this returned Ok(Disrupted).
        let _vmclock_writer = vmclock_segment(vmclock_path, 2);

        let mut client =
            Client::new_with_paths(cb_path, vmclock_path).expect("Client::new_with_paths failed");
        cb_writer.write(&ceb_v3(false, 1));

        let err = client
            .now()
            .expect_err("expected a VMClock support mismatch error");
        assert_eq!(err.kind(), NowErrorKind::SegmentNotSupported);
        assert!(err.is_vmclock_support_mismatch());
    }

    /// A client built without VMClock support errors if the daemon later enables it, and the
    /// error names the VMClock segment path.
    #[test]
    fn now_errors_when_daemon_enables_vmclock_support() {
        let cb_tempfile = NamedTempFile::new().expect("create clockbound file failed");
        let cb_temppath = cb_tempfile.into_temp_path();
        let cb_path = cb_temppath.to_str().unwrap();
        let vmclock_tempfile = NamedTempFile::new().expect("create vmclock file failed");
        let vmclock_temppath = vmclock_tempfile.into_temp_path();
        let vmclock_path = vmclock_temppath.to_str().unwrap();
        remove_file_or_directory(vmclock_path);

        let mut cb_writer = clockbound_segment(cb_path, &ceb_v3(false, 0));
        let mut client =
            Client::new_with_paths(cb_path, vmclock_path).expect("Client::new_with_paths failed");
        cb_writer.write(&ceb_v3(true, 0));

        let err = client
            .now()
            .expect_err("expected a VMClock support mismatch error");
        assert_eq!(err.kind(), NowErrorKind::SegmentNotSupported);
        assert!(err.is_vmclock_support_mismatch());
    }
    // this doesn't actually do anything at runtime. Failures detected at build time.
    #[test]
    fn client_is_send_sync() {
        fn is_send_sync<T: Send + Sync>() {}
        is_send_sync::<Client>();
    }
}
