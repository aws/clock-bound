//! Errors returned by the [`Client`](crate::Client) APIs.
//!
//! [`OpenError`] and [`NowError`] are opaque. Call `kind()` to tell failures apart, and use
//! [`Display`](std::fmt::Display) and [`source`](std::error::Error::source) for the details: the
//! representation behind each error is private and may change.

#![cfg_attr(
    not(test),
    expect(dead_code, reason = "the client does not build these errors yet")
)]

use std::path::Path;

use crate::shm::ShmError;

mod segment;
mod segment_contended;
mod segment_malformed;
mod segment_not_initialized;
mod segment_not_supported;
mod segment_version_not_supported;
mod syscall;

pub use segment::Segment;
pub use segment_contended::SegmentContended;
pub use segment_malformed::SegmentMalformed;
pub use segment_not_initialized::SegmentNotInitialized;
pub use segment_not_supported::SegmentNotSupported;
pub use segment_version_not_supported::SegmentVersionNotSupported;
pub use syscall::Syscall;

/// What went wrong when opening a [`Client`](crate::Client).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum OpenErrorKind {
    /// A system call failed while opening, reading or mapping a shared memory segment.
    Syscall,
    /// The shared memory segment is not initialized.
    ///
    /// A shared memory segment does not exist, has not been initialized by its writer yet, or
    /// the writer kept updating it and no consistent snapshot could be read. Retrying later is
    /// expected to succeed once the daemon has written to it.
    SegmentNotInitialized,
    /// A shared memory segment content cannot be used.
    ///
    /// This is a fatal error that indicates an inability to
    /// read the ClockBound shared memory segment.
    SegmentMalformed,
    /// A shared memory segment holds a version this client does not support.
    ///
    /// Either upgrade the client or downgrade the daemon.
    SegmentVersionNotSupported,
}

/// Error returned when opening a [`Client`](crate::Client).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(transparent)]
pub struct OpenError(OpenErrorRepr);

impl OpenError {
    /// The kind of failure.
    pub fn kind(&self) -> OpenErrorKind {
        match self.0 {
            OpenErrorRepr::Syscall(_) => OpenErrorKind::Syscall,
            OpenErrorRepr::SegmentNotInitialized(_) => OpenErrorKind::SegmentNotInitialized,
            OpenErrorRepr::SegmentMalformed(_) => OpenErrorKind::SegmentMalformed,
            OpenErrorRepr::SegmentVersionNotSupported(_) => {
                OpenErrorKind::SegmentVersionNotSupported
            }
        }
    }

    /// The errno of the failed system call, if the failure is a system call error.
    pub fn errno(&self) -> Option<i32> {
        match &self.0 {
            OpenErrorRepr::Syscall(error) => Some(error.errno().0),
            _ => None,
        }
    }

    /// Classify a [`ShmError`] returned while opening `segment` at `path`.
    pub(crate) fn from_shm(segment: Segment, path: &Path, error: ShmError) -> Self {
        match error {
            ShmError::SyscallError(detail, errno) => {
                Syscall::new(segment, path, detail, errno).into()
            }
            ShmError::SegmentNotInitialized(detail) => {
                SegmentNotInitialized::not_initialized(segment, path, detail).into()
            }
            ShmError::SegmentVersionNotSupported(detail) => {
                SegmentVersionNotSupported::new(segment, path, detail).into()
            }
            ShmError::SegmentMalformed(detail) => {
                SegmentMalformed::new(segment, path, detail).into()
            }
        }
    }

    /// Classify a [`ShmError`] returned by the first snapshot of `segment` at `path`.
    ///
    /// A snapshot only reports a segment as not initialized once it gave up retrying a read the
    /// writer kept interrupting.
    pub(crate) fn from_snapshot(segment: Segment, path: &Path, error: ShmError) -> Self {
        match error {
            ShmError::SegmentNotInitialized(detail) => {
                SegmentNotInitialized::from(SegmentContended::new(segment, path, detail)).into()
            }
            error => OpenError::from_shm(segment, path, error),
        }
    }

    /// Report a failed read of `segment` at `path`, right after opening it, as a failure to
    /// open it.
    #[cfg(feature = "daemon")]
    pub(crate) fn from_now(segment: Segment, path: &Path, error: NowError) -> Self {
        match error.0 {
            NowErrorRepr::SegmentMalformed(error) => error.into(),
            NowErrorRepr::SegmentContended(error) => SegmentNotInitialized::from(error).into(),
            NowErrorRepr::SegmentNotSupported(SegmentNotSupported::VersionNotSupported(error)) => {
                error.into()
            }
            // Only reported by `Client::now`, which compares the segments of a client opened
            // earlier.
            NowErrorRepr::SegmentNotSupported(
                error @ SegmentNotSupported::VMClockSupportMismatch { .. },
            ) => SegmentNotInitialized::not_initialized(segment, path, error.to_string()).into(),
        }
    }
}

/// What went wrong in [`Client::now`](crate::Client::now).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NowErrorKind {
    /// A shared memory segment content cannot be used.
    ///
    /// This is a fatal error that indicates an inability to
    /// read the ClockBound shared memory segment.
    SegmentMalformed,
    /// A shared memory segment is no longer supported by this client.
    ///
    /// It holds an unsupported version, or the ClockBound daemon
    /// changed its clock disruption support since the client
    /// was opened.
    SegmentNotSupported,
    /// The writer kept updating a shared memory segment, and no consistent snapshot could be read.
    ///
    /// Retrying later is expected to succeed.
    SegmentContended,
}

/// Error returned by [`Client::now`](crate::Client::now).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(transparent)]
pub struct NowError(NowErrorRepr);

impl NowError {
    /// The kind of failure.
    pub fn kind(&self) -> NowErrorKind {
        match self.0 {
            NowErrorRepr::SegmentMalformed(_) => NowErrorKind::SegmentMalformed,
            NowErrorRepr::SegmentNotSupported(_) => NowErrorKind::SegmentNotSupported,
            NowErrorRepr::SegmentContended(_) => NowErrorKind::SegmentContended,
        }
    }

    /// Classify a [`ShmError`] returned while reading the time from `segment` at `path`.
    ///
    /// The client only reads layout V3 segments: computing the time reads the counter and
    /// performs no system call. Should one ever be reported, the segment
    /// content is unusable.
    pub(crate) fn from_shm(segment: Segment, path: &Path, error: ShmError) -> Self {
        match error {
            ShmError::SegmentVersionNotSupported(detail) => {
                SegmentNotSupported::from(SegmentVersionNotSupported::new(segment, path, detail))
                    .into()
            }
            // A snapshot only reports a segment as not initialized once it gave up retrying a
            // read the writer kept interrupting.
            ShmError::SegmentNotInitialized(detail) => {
                SegmentContended::new(segment, path, detail).into()
            }
            ShmError::SegmentMalformed(detail) => {
                SegmentMalformed::new(segment, path, detail).into()
            }
            ShmError::SyscallError(detail, errno) => {
                SegmentMalformed::new(segment, path, format!("{detail} ({errno})")).into()
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
enum OpenErrorRepr {
    #[error(transparent)]
    Syscall(#[from] Syscall),
    #[error(transparent)]
    SegmentNotInitialized(#[from] SegmentNotInitialized),
    #[error(transparent)]
    SegmentMalformed(#[from] SegmentMalformed),
    #[error(transparent)]
    SegmentVersionNotSupported(#[from] SegmentVersionNotSupported),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[expect(
    clippy::enum_variant_names,
    reason = "each variant wraps the error type of the same name"
)]
enum NowErrorRepr {
    #[error(transparent)]
    SegmentMalformed(#[from] SegmentMalformed),
    #[error(transparent)]
    SegmentNotSupported(#[from] SegmentNotSupported),
    #[error(transparent)]
    SegmentContended(#[from] SegmentContended),
}

macro_rules! impl_from_detail {
    ($error:ident, $repr:ident: $($detail:ident),+) => {$(
        impl From<$detail> for $error {
            fn from(detail: $detail) -> Self {
                $error($repr::from(detail))
            }
        }
    )+};
}

impl_from_detail!(
    OpenError, OpenErrorRepr:
    Syscall, SegmentNotInitialized, SegmentMalformed, SegmentVersionNotSupported
);
impl_from_detail!(
    NowError, NowErrorRepr:
    SegmentMalformed, SegmentNotSupported, SegmentContended
);

#[cfg(test)]
mod test {
    use errno::Errno;
    use rstest::rstest;

    use super::*;

    fn path() -> &'static Path {
        Path::new("/some/path")
    }

    fn detail() -> String {
        String::from("detail")
    }

    #[test]
    fn open_error_from_shm_syscall_keeps_errno() {
        let error = OpenError::from_shm(
            Segment::ClockBound,
            path(),
            ShmError::SyscallError(String::from("mmap failed"), Errno(libc::ENOMEM)),
        );
        assert_eq!(
            error,
            Syscall::new(
                Segment::ClockBound,
                path(),
                String::from("mmap failed"),
                Errno(libc::ENOMEM)
            )
            .into()
        );
    }

    #[test]
    fn open_error_errno_is_set_only_for_syscall_errors() {
        let syscall = OpenError::from_shm(
            Segment::ClockBound,
            path(),
            ShmError::SyscallError(detail(), Errno(libc::ENOMEM)),
        );
        assert_eq!(syscall.errno(), Some(libc::ENOMEM));

        let malformed = OpenError::from_shm(
            Segment::ClockBound,
            path(),
            ShmError::SegmentMalformed(detail()),
        );
        assert_eq!(malformed.errno(), None);
    }

    #[rstest]
    #[case::not_initialized(
        ShmError::SegmentNotInitialized(detail()),
        SegmentNotInitialized::not_initialized(Segment::VMClock, path(), detail()).into()
    )]
    #[case::malformed(
        ShmError::SegmentMalformed(detail()),
        SegmentMalformed::new(Segment::VMClock, path(), detail()).into()
    )]
    #[case::version_not_supported(
        ShmError::SegmentVersionNotSupported(detail()),
        SegmentVersionNotSupported::new(Segment::VMClock, path(), detail()).into()
    )]
    fn open_error_from_shm_classifies_segment_errors(
        #[case] shm_error: ShmError,
        #[case] expected: OpenError,
    ) {
        assert_eq!(
            OpenError::from_shm(Segment::VMClock, path(), shm_error),
            expected
        );
    }

    #[test]
    fn open_error_from_snapshot_reports_contention_as_not_initialized() {
        assert_eq!(
            OpenError::from_snapshot(
                Segment::ClockBound,
                path(),
                ShmError::SegmentNotInitialized(detail()),
            ),
            SegmentNotInitialized::from(SegmentContended::new(
                Segment::ClockBound,
                path(),
                detail()
            ))
            .into()
        );
    }

    #[test]
    fn open_error_from_snapshot_classifies_other_errors_as_open() {
        assert_eq!(
            OpenError::from_snapshot(
                Segment::ClockBound,
                path(),
                ShmError::SegmentVersionNotSupported(detail())
            ),
            OpenError::from_shm(
                Segment::ClockBound,
                path(),
                ShmError::SegmentVersionNotSupported(detail())
            )
        );
    }

    #[rstest]
    #[case::version_not_supported(
        ShmError::SegmentVersionNotSupported(detail()),
        SegmentNotSupported::from(
            SegmentVersionNotSupported::new(Segment::ClockBound, path(), detail())
        )
        .into()
    )]
    #[case::contended(
        ShmError::SegmentNotInitialized(detail()),
        SegmentContended::new(Segment::ClockBound, path(), detail()).into()
    )]
    #[case::malformed(
        ShmError::SegmentMalformed(detail()),
        SegmentMalformed::new(Segment::ClockBound, path(), detail()).into()
    )]
    #[case::syscall(
        ShmError::SyscallError(detail(), Errno(libc::EINVAL)),
        SegmentMalformed::new(
            Segment::ClockBound,
            path(),
            format!("detail ({})", Errno(libc::EINVAL))
        )
        .into()
    )]
    fn now_error_from_shm_classifies_errors(
        #[case] shm_error: ShmError,
        #[case] expected: NowError,
    ) {
        assert_eq!(
            NowError::from_shm(Segment::ClockBound, path(), shm_error),
            expected
        );
    }

    #[cfg(feature = "daemon")]
    #[test]
    fn open_error_from_now_keeps_shared_errors() {
        let malformed = SegmentMalformed::new(Segment::VMClock, path(), detail());
        assert_eq!(
            OpenError::from_now(Segment::VMClock, path(), malformed.clone().into()),
            malformed.into()
        );
        let version = SegmentVersionNotSupported::new(Segment::VMClock, path(), detail());
        assert_eq!(
            OpenError::from_now(
                Segment::VMClock,
                path(),
                SegmentNotSupported::from(version.clone()).into()
            ),
            version.into()
        );
        let mismatch = SegmentNotSupported::vmclock_support_mismatch(path());
        assert_eq!(
            OpenError::from_now(Segment::VMClock, path(), mismatch.clone().into()),
            SegmentNotInitialized::not_initialized(Segment::VMClock, path(), mismatch.to_string())
                .into()
        );
        let contended = SegmentContended::new(Segment::VMClock, path(), detail());
        assert_eq!(
            OpenError::from_now(Segment::VMClock, path(), contended.clone().into()),
            SegmentNotInitialized::from(contended).into()
        );
    }
}
