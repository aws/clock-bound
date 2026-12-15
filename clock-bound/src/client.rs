//! Backwards compatible paths and names for the ClockBound 2.X client API.
//!
//! New code should use the crate-root items instead, e.g. [`clock_bound::Client`](crate::Client)
//! rather than `clock_bound::client::ClockBoundClient`.
//!
//! [`ClockBoundClient`] wraps [`Client`] and reports errors as the ClockBound 2.X
//! [`ClockBoundError`] struct, rather than the [`OpenError`] and [`NowError`] types.

use errno::Errno;
use nix::sys::time::TimeSpec;

use crate::TimeWindow;
use crate::{Client, NowError, NowErrorKind, OpenError, OpenErrorKind};

pub use crate::ClockStatus;
pub use crate::SHM_DEFAULT_PATH as CLOCKBOUND_SHM_DEFAULT_PATH;
pub use crate::VMCLOCK_DEFAULT_PATH as VMCLOCK_SHM_DEFAULT_PATH;

/// The result of [`ClockBoundClient::now`], in its ClockBound 2.x shape.
///
/// The same information as a [`TimeWindow`], with public fields. Convert a [`TimeWindow`] with
/// [`From`] or `.into()`. New code should use [`TimeWindow`] and its getters.
#[derive(PartialEq, Eq, Clone, Debug)]
pub struct ClockBoundNowResult {
    /// The earliest time that true time can be.
    pub earliest: TimeSpec,
    /// The latest time that true time can be.
    pub latest: TimeSpec,
    /// The status of the clock, which says whether the window can be trusted.
    pub clock_status: ClockStatus,
}

impl From<TimeWindow> for ClockBoundNowResult {
    fn from(window: TimeWindow) -> Self {
        ClockBoundNowResult {
            earliest: window.earliest(),
            latest: window.latest(),
            clock_status: window.clock_status(),
        }
    }
}

/// The ClockBound 2.X client.
///
/// Use it to return current time, the clock error bound and clock status associated with it.
pub struct ClockBoundClient(Client);

impl ClockBoundClient {
    /// Creates and returns a new [`ClockBoundClient`], using the default paths to the two shared
    /// memory segments.
    ///
    /// # Errors
    /// Returns [`ClockBoundError`] if the shared memory segments cannot be open or accessed.
    pub fn new() -> Result<ClockBoundClient, ClockBoundError> {
        Ok(ClockBoundClient(Client::new()?))
    }

    /// Creates and returns a new [`ClockBoundClient`], using the default path to the VMClock
    /// device shared memory segment.
    ///
    /// # Errors
    /// Returns [`ClockBoundError`] if the shared memory segments cannot be open or accessed.
    pub fn new_with_path(clockbound_shm_path: &str) -> Result<ClockBoundClient, ClockBoundError> {
        Ok(ClockBoundClient(Client::new_with_path(
            clockbound_shm_path,
        )?))
    }

    /// Creates and returns a new [`ClockBoundClient`], explicitly specifying the paths to the two
    /// shared memory segments.
    ///
    /// # Errors
    /// Returns [`ClockBoundError`] if the shared memory segments cannot be open or accessed.
    pub fn new_with_paths(
        clockbound_shm_path: &str,
        vmclock_shm_path: &str,
    ) -> Result<ClockBoundClient, ClockBoundError> {
        Ok(ClockBoundClient(Client::new_with_paths(
            clockbound_shm_path,
            vmclock_shm_path,
        )?))
    }

    /// Read the current time, but with a bound on accuracy and a status.
    ///
    /// See [`Client::now`].
    ///
    /// # Errors
    /// Returns [`ClockBoundError`] if the shared memory segments cannot be read.
    pub fn now(&mut self) -> Result<ClockBoundNowResult, ClockBoundError> {
        Ok(self.0.now()?.into())
    }
}

/// Error returned by the [`ClockBoundClient`] APIs.
///
/// `detail` holds the [`Display`](std::fmt::Display) message of the underlying [`OpenError`] or
/// [`NowError`].
#[derive(Debug)]
pub struct ClockBoundError {
    pub kind: ClockBoundErrorKind,
    pub errno: Errno,
    pub detail: String,
}

/// The category of a [`ClockBoundError`].
#[derive(Hash, PartialEq, Eq, Clone, Debug)]
pub enum ClockBoundErrorKind {
    Syscall,
    SegmentNotInitialized,
    SegmentMalformed,
    /// Kept for compatibility, no longer returned.
    CausalityBreach,
    SegmentVersionNotSupported,
}

impl From<OpenError> for ClockBoundError {
    fn from(error: OpenError) -> Self {
        let kind = match error.kind() {
            OpenErrorKind::Syscall => ClockBoundErrorKind::Syscall,
            OpenErrorKind::SegmentNotInitialized => ClockBoundErrorKind::SegmentNotInitialized,
            OpenErrorKind::SegmentMalformed => ClockBoundErrorKind::SegmentMalformed,
            OpenErrorKind::SegmentVersionNotSupported => {
                ClockBoundErrorKind::SegmentVersionNotSupported
            }
        };
        ClockBoundError {
            kind,
            errno: Errno(error.errno().unwrap_or(0)),
            detail: error.to_string(),
        }
    }
}

impl From<NowError> for ClockBoundError {
    fn from(error: NowError) -> Self {
        let kind = match error.kind() {
            NowErrorKind::SegmentMalformed => ClockBoundErrorKind::SegmentMalformed,
            NowErrorKind::SegmentContended => ClockBoundErrorKind::SegmentNotInitialized,
            NowErrorKind::SegmentNotSupported if error.is_vmclock_support_mismatch() => {
                ClockBoundErrorKind::SegmentNotInitialized
            }
            NowErrorKind::SegmentNotSupported => ClockBoundErrorKind::SegmentVersionNotSupported,
        };
        ClockBoundError {
            kind,
            errno: Errno(0),
            detail: error.to_string(),
        }
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::error::Segment;
    use crate::shm::ShmError;
    use std::path::Path;

    fn path() -> &'static Path {
        Path::new("/some/path")
    }

    fn detail() -> String {
        String::from("detail")
    }

    #[test]
    fn open_error_conversion() {
        let cases = [
            (
                OpenError::invalid_path(Segment::ClockBound, path()),
                ClockBoundErrorKind::SegmentNotInitialized,
                0,
            ),
            (
                OpenError::not_found(Segment::ClockBound, path()),
                ClockBoundErrorKind::SegmentNotInitialized,
                0,
            ),
            (
                OpenError::from_shm(
                    Segment::ClockBound,
                    path(),
                    ShmError::SyscallError(detail(), Errno(libc::EACCES)),
                ),
                ClockBoundErrorKind::Syscall,
                libc::EACCES,
            ),
            (
                OpenError::from_shm(
                    Segment::VMClock,
                    path(),
                    ShmError::SegmentNotInitialized(detail()),
                ),
                ClockBoundErrorKind::SegmentNotInitialized,
                0,
            ),
            (
                OpenError::from_shm(
                    Segment::VMClock,
                    path(),
                    ShmError::SegmentMalformed(detail()),
                ),
                ClockBoundErrorKind::SegmentMalformed,
                0,
            ),
            (
                OpenError::from_shm(
                    Segment::VMClock,
                    path(),
                    ShmError::SegmentVersionNotSupported(detail()),
                ),
                ClockBoundErrorKind::SegmentVersionNotSupported,
                0,
            ),
            (
                OpenError::from_snapshot(
                    Segment::ClockBound,
                    path(),
                    ShmError::SegmentNotInitialized(detail()),
                ),
                ClockBoundErrorKind::SegmentNotInitialized,
                0,
            ),
        ];
        for (error, kind, errno) in cases {
            let expected_detail = error.to_string();
            let legacy = ClockBoundError::from(error);
            assert_eq!(legacy.kind, kind, "{expected_detail}");
            assert_eq!(legacy.errno, Errno(errno), "{expected_detail}");
            assert_eq!(legacy.detail, expected_detail);
        }
    }

    #[test]
    fn now_error_conversion() {
        let cases = [
            (
                NowError::from_shm(
                    Segment::VMClock,
                    path(),
                    ShmError::SegmentNotInitialized(detail()),
                ),
                ClockBoundErrorKind::SegmentNotInitialized,
            ),
            (
                NowError::from_shm(
                    Segment::VMClock,
                    path(),
                    ShmError::SegmentVersionNotSupported(detail()),
                ),
                ClockBoundErrorKind::SegmentVersionNotSupported,
            ),
            (
                NowError::from_shm(
                    Segment::ClockBound,
                    path(),
                    ShmError::SegmentMalformed(detail()),
                ),
                ClockBoundErrorKind::SegmentMalformed,
            ),
            (
                NowError::vmclock_support_mismatch(path(), true),
                ClockBoundErrorKind::SegmentNotInitialized,
            ),
        ];
        for (error, kind) in cases {
            let expected_detail = error.to_string();
            let legacy = ClockBoundError::from(error);
            assert_eq!(legacy.kind, kind, "{expected_detail}");
            assert_eq!(legacy.errno, Errno(0), "{expected_detail}");
            assert_eq!(legacy.detail, expected_detail);
        }
    }

    #[test]
    fn new_with_path_does_not_exist() {
        let error = ClockBoundClient::new_with_path("/does/not/exist")
            .err()
            .expect("expected an error");
        assert_eq!(error.kind, ClockBoundErrorKind::SegmentNotInitialized);
        assert_eq!(error.errno, Errno(0));
    }

    // this doesn't actually do anything at runtime. Failures detected at build time.
    #[test]
    fn client_is_send_sync() {
        fn is_send_sync<T: Send + Sync>() {}
        is_send_sync::<ClockBoundClient>();
    }
}
