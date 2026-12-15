//! Errors returned by the [`Client`](crate::Client) APIs.
//!
//! [`OpenError`] and [`NowError`] are opaque. Call `kind()` to tell failures apart, and use
//! [`Display`](std::fmt::Display) and [`source`](std::error::Error::source) for the details: the
//! representation behind each error is private and may change.

use std::path::Path;

use crate::shm::ShmError;

mod detail;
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
///
/// Returned by [`OpenError::kind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum OpenErrorKind {
    /// A system call failed while opening, reading or mapping a shared memory segment.
    ///
    /// [`OpenError::errno`] returns the error number, for example `EACCES` when the process cannot
    /// read the segment.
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
///
/// The error is opaque. Call [`kind`](OpenError::kind) to tell failures apart, and use the
/// [`Display`](std::fmt::Display) message and the [`source`](std::error::Error::source) chain for
/// the details, which are meant for logs rather than for matching.
///
/// # Examples
///
/// ```no_run
/// use clock_bound::{Client, OpenErrorKind};
///
/// match Client::new() {
///     Ok(_client) => {}
///     Err(error) if error.kind() == OpenErrorKind::SegmentNotInitialized => {
///         eprintln!("the daemon is not ready, retry later: {error}");
///     }
///     Err(error) => eprintln!("cannot open ClockBound: {error}"),
/// }
/// ```
#[derive(Debug, thiserror::Error)]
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
    ///
    /// Returns `None` unless [`kind`](OpenError::kind) is [`OpenErrorKind::Syscall`].
    pub fn errno(&self) -> Option<i32> {
        match &self.0 {
            OpenErrorRepr::Syscall(error) => Some(error.errno().0),
            _ => None,
        }
    }

    /// No `segment` exists at `path`.
    pub(crate) fn not_found(segment: Segment, path: &Path) -> Self {
        SegmentNotInitialized::not_found(segment, path).into()
    }

    /// `path` cannot be used to open `segment`.
    pub(crate) fn invalid_path(segment: Segment, path: &Path) -> Self {
        SegmentNotInitialized::invalid_path(segment, path).into()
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

    /// The segment the failure is about.
    #[cfg(feature = "daemon")]
    pub(crate) fn segment(&self) -> Segment {
        match &self.0 {
            OpenErrorRepr::Syscall(error) => error.segment(),
            OpenErrorRepr::SegmentNotInitialized(error) => error.segment(),
            OpenErrorRepr::SegmentMalformed(error) => error.segment(),
            OpenErrorRepr::SegmentVersionNotSupported(error) => error.segment(),
        }
    }

    /// Whether no segment exists at the path.
    #[cfg(feature = "daemon")]
    pub(crate) fn is_not_found(&self) -> bool {
        match &self.0 {
            OpenErrorRepr::Syscall(error) => error.errno().0 == libc::ENOENT,
            OpenErrorRepr::SegmentNotInitialized(error) => {
                matches!(error, SegmentNotInitialized::NotFound { .. })
            }
            _ => false,
        }
    }

    /// Whether the segment exists, but its writer has not completed writing it yet.
    #[cfg(feature = "daemon")]
    pub(crate) fn is_incomplete(&self) -> bool {
        match &self.0 {
            OpenErrorRepr::SegmentNotInitialized(error) => matches!(
                error,
                SegmentNotInitialized::NotInitialized { .. } | SegmentNotInitialized::Contended(_)
            ),
            _ => false,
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
///
/// Returned by [`NowError::kind`].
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
///
/// The error is opaque. Call [`kind`](NowError::kind) to tell failures apart, and use the
/// [`Display`](std::fmt::Display) message and the [`source`](std::error::Error::source) chain for
/// the details, which are meant for logs rather than for matching.
///
/// # Examples
///
/// ```no_run
/// use clock_bound::{Client, NowErrorKind};
///
/// # fn main() -> Result<(), clock_bound::OpenError> {
/// let mut client = Client::new()?;
/// match client.now() {
///     Ok(window) => println!("{:?}", window.clock_status()),
///     Err(error) if error.kind() == NowErrorKind::SegmentContended => {
///         // the daemon was busy updating the segment, try again
///     }
///     Err(error) => eprintln!("cannot read the time: {error}"),
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug, thiserror::Error)]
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

    /// The ClockBound daemon's clock disruption support no longer matches whether the client
    /// reads the VMClock segment at `vmclock_shm_path`.
    pub(crate) fn vmclock_support_mismatch(
        vmclock_shm_path: &Path,
        expected_disruption: bool,
    ) -> Self {
        SegmentNotSupported::vmclock_support_mismatch(vmclock_shm_path, expected_disruption).into()
    }

    /// Whether the failure is a mismatch between the daemon's clock disruption support and
    /// whether the client reads the VMClock segment.
    pub(crate) fn is_vmclock_support_mismatch(&self) -> bool {
        matches!(
            self.0,
            NowErrorRepr::SegmentNotSupported(SegmentNotSupported::VMClockSupportMismatch { .. })
        )
    }

    /// The segment the failure is about, if it is about a single one.
    #[cfg(feature = "daemon")]
    pub(crate) fn segment(&self) -> Option<Segment> {
        match &self.0 {
            NowErrorRepr::SegmentMalformed(error) => Some(error.segment()),
            NowErrorRepr::SegmentContended(error) => Some(error.segment()),
            NowErrorRepr::SegmentNotSupported(SegmentNotSupported::VersionNotSupported(error)) => {
                Some(error.segment())
            }
            NowErrorRepr::SegmentNotSupported(SegmentNotSupported::VMClockSupportMismatch {
                ..
            }) => None,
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
    use std::collections::BTreeSet;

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
            error.0,
            OpenError::from(Syscall::new(
                Segment::ClockBound,
                path(),
                String::from("mmap failed"),
                Errno(libc::ENOMEM)
            ))
            .0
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
            OpenError::from_shm(Segment::VMClock, path(), shm_error).0,
            expected.0
        );
    }

    #[test]
    fn open_error_from_snapshot_reports_contention_as_not_initialized() {
        assert_eq!(
            OpenError::from_snapshot(
                Segment::ClockBound,
                path(),
                ShmError::SegmentNotInitialized(detail()),
            )
            .0,
            OpenError::from(SegmentNotInitialized::from(SegmentContended::new(
                Segment::ClockBound,
                path(),
                detail()
            )))
            .0
        );
    }

    #[test]
    fn open_error_from_snapshot_classifies_other_errors_as_open() {
        assert_eq!(
            OpenError::from_snapshot(
                Segment::ClockBound,
                path(),
                ShmError::SegmentVersionNotSupported(detail())
            )
            .0,
            OpenError::from_shm(
                Segment::ClockBound,
                path(),
                ShmError::SegmentVersionNotSupported(detail())
            )
            .0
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
            NowError::from_shm(Segment::ClockBound, path(), shm_error).0,
            expected.0
        );
    }

    #[cfg(feature = "daemon")]
    #[test]
    fn open_error_from_now_keeps_shared_errors() {
        let malformed = SegmentMalformed::new(Segment::VMClock, path(), detail());
        assert_eq!(
            OpenError::from_now(Segment::VMClock, path(), malformed.clone().into()).0,
            OpenError::from(malformed).0
        );

        let version = SegmentVersionNotSupported::new(Segment::VMClock, path(), detail());
        assert_eq!(
            OpenError::from_now(
                Segment::VMClock,
                path(),
                SegmentNotSupported::from(version.clone()).into()
            )
            .0,
            OpenError::from(version).0
        );

        let mismatch = SegmentNotSupported::vmclock_support_mismatch(path(), true);
        assert_eq!(
            OpenError::from_now(Segment::VMClock, path(), mismatch.clone().into()).0,
            OpenError::from(SegmentNotInitialized::not_initialized(
                Segment::VMClock,
                path(),
                mismatch.to_string()
            ))
            .0
        );

        let contended = SegmentContended::new(Segment::VMClock, path(), detail());
        assert_eq!(
            OpenError::from_now(Segment::VMClock, path(), contended.clone().into()).0,
            OpenError::from(SegmentNotInitialized::from(contended)).0
        );
    }

    /// The longest `Display` output of an error, in characters, when its segment is at a default
    /// path. The explanation of a failure belongs in the error `source`, not in `Display`.
    const MAX_DISPLAY_LEN: usize = 128;

    /// An explanation far longer than any a segment reader produces.
    fn long_detail() -> String {
        "x".repeat(512)
    }

    /// The segments, and the default path of each.
    ///
    /// The `match` has no wildcard arm: adding a [`Segment`] fails to compile here until it is
    /// listed, and then fails `all_segments_are_listed` until `SEGMENT_COUNT` is raised.
    const SEGMENT_COUNT: usize = 2;

    fn segment_index(segment: Segment) -> usize {
        match segment {
            Segment::ClockBound => 0,
            Segment::VMClock => 1,
        }
    }

    fn default_path(segment: Segment) -> &'static Path {
        Path::new(match segment {
            Segment::ClockBound => crate::SHM_DEFAULT_PATH,
            Segment::VMClock => crate::VMCLOCK_DEFAULT_PATH,
        })
    }

    fn all_segments() -> [Segment; SEGMENT_COUNT] {
        [Segment::ClockBound, Segment::VMClock]
    }

    /// The index of a variant of [`OpenErrorRepr`] or of the error nested in it.
    ///
    /// The `match` has no wildcard arm: adding a variant fails to compile here until it is given
    /// an index, and then fails `open_error_samples_cover_every_variant` until `OPEN_VARIANTS` is
    /// raised and a sample of the variant is built in `open_errors`.
    const OPEN_VARIANTS: usize = 7;

    fn open_variant(error: &OpenError) -> usize {
        match &error.0 {
            OpenErrorRepr::Syscall(_) => 0,
            OpenErrorRepr::SegmentNotInitialized(error) => match error {
                SegmentNotInitialized::NotFound { .. } => 1,
                SegmentNotInitialized::InvalidPath { .. } => 2,
                SegmentNotInitialized::NotInitialized { .. } => 3,
                SegmentNotInitialized::Contended(_) => 4,
            },
            OpenErrorRepr::SegmentMalformed(_) => 5,
            OpenErrorRepr::SegmentVersionNotSupported(_) => 6,
        }
    }

    /// One sample of every [`OpenError`] variant for `segment` at its default path.
    fn open_errors(segment: Segment) -> Vec<OpenError> {
        let path = default_path(segment);
        vec![
            Syscall::new(segment, path, long_detail(), Errno(libc::ENOMEM)).into(),
            SegmentNotInitialized::not_found(segment, path).into(),
            SegmentNotInitialized::invalid_path(segment, path).into(),
            SegmentNotInitialized::not_initialized(segment, path, long_detail()).into(),
            SegmentNotInitialized::from(SegmentContended::new(segment, path, long_detail())).into(),
            SegmentMalformed::new(segment, path, long_detail()).into(),
            SegmentVersionNotSupported::new(segment, path, long_detail()).into(),
        ]
    }

    /// The index of a variant of [`NowErrorRepr`] or of the error nested in it. Exhaustive like
    /// [`open_variant`].
    const NOW_VARIANTS: usize = 5;

    fn now_variant(error: &NowError) -> usize {
        match &error.0 {
            NowErrorRepr::SegmentMalformed(_) => 0,
            NowErrorRepr::SegmentNotSupported(error) => match error {
                SegmentNotSupported::VersionNotSupported(_) => 1,
                SegmentNotSupported::VMClockSupportMismatch {
                    expected_disruption: true,
                    ..
                } => 2,
                SegmentNotSupported::VMClockSupportMismatch {
                    expected_disruption: false,
                    ..
                } => 3,
            },
            NowErrorRepr::SegmentContended(_) => 4,
        }
    }

    /// One sample of every [`NowError`] variant for `segment` at its default path.
    fn now_errors(segment: Segment) -> Vec<NowError> {
        let path = default_path(segment);
        vec![
            SegmentMalformed::new(segment, path, long_detail()).into(),
            SegmentNotSupported::from(SegmentVersionNotSupported::new(
                segment,
                path,
                long_detail(),
            ))
            .into(),
            SegmentNotSupported::vmclock_support_mismatch(path, true).into(),
            SegmentNotSupported::vmclock_support_mismatch(path, false).into(),
            SegmentContended::new(segment, path, long_detail()).into(),
        ]
    }

    #[test]
    fn all_segments_are_listed() {
        let indexes: BTreeSet<_> = all_segments().into_iter().map(segment_index).collect();
        assert_eq!(indexes, (0..SEGMENT_COUNT).collect());
    }

    #[test]
    fn open_error_samples_cover_every_variant() {
        for segment in all_segments() {
            let indexes: BTreeSet<_> = open_errors(segment).iter().map(open_variant).collect();
            assert_eq!(indexes, (0..OPEN_VARIANTS).collect(), "{segment}");
        }
    }

    #[test]
    fn now_error_samples_cover_every_variant() {
        for segment in all_segments() {
            let indexes: BTreeSet<_> = now_errors(segment).iter().map(now_variant).collect();
            assert_eq!(indexes, (0..NOW_VARIANTS).collect(), "{segment}");
        }
    }

    /// Assert that no error is longer than [`MAX_DISPLAY_LEN`] with its segment at a default path,
    /// whatever its explanation says, and that the explanation stays out of `Display`.
    #[test]
    fn display_is_short_for_every_error() {
        let errors = all_segments().into_iter().flat_map(|segment| {
            let open = open_errors(segment)
                .into_iter()
                .map(|error| Box::new(error) as Box<dyn std::error::Error>);
            let now = now_errors(segment)
                .into_iter()
                .map(|error| Box::new(error) as Box<dyn std::error::Error>);
            open.chain(now)
        });

        for error in errors {
            let message = error.to_string();
            let len = message.chars().count();
            assert!(
                len <= MAX_DISPLAY_LEN,
                "{len} characters, over the {MAX_DISPLAY_LEN} limit: {message}"
            );
            assert!(
                !message.contains(&long_detail()),
                "the explanation belongs in the source: {message}"
            );
        }
    }
}
