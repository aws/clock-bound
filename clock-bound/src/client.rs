//! A compatibility layer for code written against the ClockBound 2.x client API.
//!
//! The module keeps the 2.x paths and names compiling, so a program can move to this crate
//! version without changes. New code should use [`Client`] at the crate root instead.
//!
//! [`ClockBoundClient`] wraps [`Client`] and reports errors as the 2.x [`ClockBoundError`]
//! struct rather than [`OpenError`] and [`NowError`].
//!
//! [`ClockBoundNowResult`] is the 2.x result struct, with public fields. [`TimeWindow`], the
//! type [`Client::now`] returns, keeps its fields private and exposes getters instead. Convert a
//! [`TimeWindow`] into a [`ClockBoundNowResult`] with [`From`] or `.into()`. New code should
//! use [`TimeWindow`] and its getters.
//!
//! Like the rest of this crate, the types in this module follow the stability policy in the
//! [crate documentation](crate#feature-flags).
//!
//! # Migrating
//!
//! | 2.x name | Use instead |
//! | --- | --- |
//! | [`ClockBoundClient`] | [`Client`] |
//! | [`ClockBoundError`], [`ClockBoundErrorKind`] | [`OpenError`], [`NowError`] and their `kind()` |
//! | [`ClockBoundNowResult`] | [`TimeWindow`], read with its [`earliest`](TimeWindow::earliest), [`latest`](TimeWindow::latest) and [`clock_status`](TimeWindow::clock_status) getters |
//! | [`CLOCKBOUND_SHM_DEFAULT_PATH`] | [`SHM_DEFAULT_PATH`] |
//! | [`VMCLOCK_SHM_DEFAULT_PATH`] | [`VMCLOCK_DEFAULT_PATH`] |
//!
//! # Examples
//!
//! ```no_run
//! use clock_bound::client::ClockBoundClient;
//!
//! # fn main() -> Result<(), clock_bound::client::ClockBoundError> {
//! let mut client = ClockBoundClient::new()?;
//! let result = client.now()?;
//! println!("{:?} to {:?}", result.earliest, result.latest);
//! # Ok(())
//! # }
//! ```

use errno::Errno;
use nix::sys::time::TimeSpec;

use crate::TimeWindow;
use crate::{Client, NowError, NowErrorKind, OpenError, OpenErrorKind};
#[cfg(doc)]
use crate::{SHM_DEFAULT_PATH, VMCLOCK_DEFAULT_PATH};

/// The same type as [`crate::ClockStatus`], which keeps its 2.x name.
pub use crate::ClockStatus;
/// The 2.x name of [`SHM_DEFAULT_PATH`].
pub use crate::SHM_DEFAULT_PATH as CLOCKBOUND_SHM_DEFAULT_PATH;
/// The 2.x name of [`VMCLOCK_DEFAULT_PATH`].
pub use crate::VMCLOCK_DEFAULT_PATH as VMCLOCK_SHM_DEFAULT_PATH;

/// The result of [`ClockBoundClient::now`], in its ClockBound 2.x shape.
///
/// The same information as a [`TimeWindow`], with public fields. Convert a [`TimeWindow`] with
/// [`From`] or `.into()`. New code should use [`TimeWindow`] and its getters.
///
/// # Examples
///
/// ```no_run
/// use clock_bound::client::ClockBoundClient;
///
/// # fn main() -> Result<(), clock_bound::client::ClockBoundError> {
/// let mut client = ClockBoundClient::new()?;
/// let result = client.now()?;
/// println!("{:?} to {:?}, {:?}", result.earliest, result.latest, result.clock_status);
/// # Ok(())
/// # }
/// ```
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

/// The ClockBound 2.x client.
///
/// A thin wrapper around [`Client`] that returns [`ClockBoundError`]. New code should use
/// [`Client`] directly.
pub struct ClockBoundClient(Client);

impl ClockBoundClient {
    /// Creates a [`ClockBoundClient`] that reads the segments at their default paths.
    ///
    /// See [`Client::new`].
    ///
    /// # Errors
    /// Returns [`ClockBoundError`] if the shared memory segments cannot be opened or accessed.
    pub fn new() -> Result<ClockBoundClient, ClockBoundError> {
        Ok(ClockBoundClient(Client::new()?))
    }

    /// Creates a [`ClockBoundClient`] that reads the ClockBound segment at `clockbound_shm_path`
    /// and the VMClock segment at its default path.
    ///
    /// See [`Client::new_with_path`].
    ///
    /// # Errors
    /// Returns [`ClockBoundError`] if the shared memory segments cannot be opened or accessed.
    pub fn new_with_path(clockbound_shm_path: &str) -> Result<ClockBoundClient, ClockBoundError> {
        Ok(ClockBoundClient(Client::new_with_path(
            clockbound_shm_path,
        )?))
    }

    /// Creates a [`ClockBoundClient`] that reads the segments at the given paths.
    ///
    /// See [`Client::new_with_paths`].
    ///
    /// # Errors
    /// Returns [`ClockBoundError`] if the shared memory segments cannot be opened or accessed.
    pub fn new_with_paths(
        clockbound_shm_path: &str,
        vmclock_shm_path: &str,
    ) -> Result<ClockBoundClient, ClockBoundError> {
        Ok(ClockBoundClient(Client::new_with_paths(
            clockbound_shm_path,
            vmclock_shm_path,
        )?))
    }

    /// Reads the current time with a bound on its error, and the status of the clock.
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
/// The 2.x error shape, converted from [`OpenError`] or [`NowError`]. New code should use those
/// types, which also keep the [`source`](std::error::Error::source) chain.
#[derive(Debug)]
pub struct ClockBoundError {
    /// The category of the error.
    pub kind: ClockBoundErrorKind,
    /// The errno of the failed system call. It is `0` unless `kind` is
    /// [`ClockBoundErrorKind::Syscall`].
    pub errno: Errno,
    /// The [`Display`](std::fmt::Display) message of the underlying [`OpenError`] or
    /// [`NowError`].
    pub detail: String,
}

/// The category of a [`ClockBoundError`].
#[derive(Hash, PartialEq, Eq, Clone, Debug)]
pub enum ClockBoundErrorKind {
    /// A system call failed. See [`OpenErrorKind::Syscall`].
    Syscall,
    /// A segment is missing, not initialized, or could not be read consistently. Retrying later
    /// is expected to succeed. See [`OpenErrorKind::SegmentNotInitialized`].
    SegmentNotInitialized,
    /// A segment content cannot be used. See [`OpenErrorKind::SegmentMalformed`].
    SegmentMalformed,
    /// Kept for compatibility, no longer returned.
    CausalityBreach,
    /// A segment holds a version this client does not support. See
    /// [`OpenErrorKind::SegmentVersionNotSupported`].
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
