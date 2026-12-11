//! [`SegmentNotSupported`]: a shared memory segment is no longer supported by the client.

use std::path::{Path, PathBuf};

use super::SegmentVersionNotSupported;

/// A shared memory segment is no longer supported by the client reading it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SegmentNotSupported {
    /// The segment now holds a version this client does not support.
    #[error(transparent)]
    VersionNotSupported(#[from] SegmentVersionNotSupported),
    /// The ClockBound daemon's clock disruption support no longer matches the client's.
    ///
    /// The client decides at open whether to read the VMClock shared memory segment, based on
    /// whether the ClockBound daemon has clock disruption support enabled. This error is not
    /// expected with the current version of the ClockBound daemon, which never changes its clock
    /// disruption support while running. It is only expected after a daemon upgrade, where the
    /// new daemon version has a differing support for clock disruption than the version the
    /// client was opened against.
    #[error(
        "Disruption support mismatch at {}, disruption_support expected {expected_disruption}",
        .vmclock_shm_path.display()
    )]
    VMClockSupportMismatch {
        vmclock_shm_path: PathBuf,
        /// Whether the daemon has clock disruption support enabled, which the client is
        /// expected to match by reading the VMClock segment.
        expected_disruption: bool,
    },
}

impl SegmentNotSupported {
    /// The ClockBound daemon's clock disruption support no longer matches whether the client reads
    /// the VMClock segment at `vmclock_shm_path`.
    ///
    /// Not expected with the current ClockBound daemon. Only expected after a daemon upgrade to a
    /// version with a differing support for clock disruption.
    pub fn vmclock_support_mismatch(vmclock_shm_path: &Path, expected_disruption: bool) -> Self {
        SegmentNotSupported::VMClockSupportMismatch {
            vmclock_shm_path: vmclock_shm_path.to_path_buf(),
            expected_disruption,
        }
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::error::Segment;

    fn path() -> &'static Path {
        Path::new("/some/path")
    }

    #[test]
    fn vmclock_support_mismatch() {
        let mismatch = SegmentNotSupported::vmclock_support_mismatch(path(), true);
        assert!(matches!(
            mismatch,
            SegmentNotSupported::VMClockSupportMismatch {
                expected_disruption: true,
                ..
            }
        ));
        assert_eq!(
            mismatch.to_string(),
            "Disruption support mismatch at /some/path, disruption_support expected true"
        );
    }

    #[test]
    fn version_not_supported_keeps_its_message() {
        let version =
            SegmentVersionNotSupported::new(Segment::ClockBound, path(), String::from("detail"));
        let error = SegmentNotSupported::from(version.clone());
        assert_eq!(
            error,
            SegmentNotSupported::VersionNotSupported(version.clone())
        );
        assert_eq!(error.to_string(), version.to_string());
    }
}
