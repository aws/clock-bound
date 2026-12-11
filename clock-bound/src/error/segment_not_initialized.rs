//! [`SegmentNotInitialized`]: a shared memory segment cannot be read yet.

use std::path::{Path, PathBuf};

use super::detail::Detail;
use super::{Segment, SegmentContended};

/// A shared memory segment does not exist, has not been initialized by its writer yet, or could
/// not be read consistently while its writer kept updating it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SegmentNotInitialized {
    /// No segment exists at the path.
    #[error("{segment} shm {} not found", .path.display())]
    NotFound { segment: Segment, path: PathBuf },
    /// The path cannot be used to open a segment, e.g. it contains a NUL byte.
    #[error("{segment} shm path invalid: {}", .path.display())]
    InvalidPath { segment: Segment, path: PathBuf },
    /// The segment exists but its writer has not initialized it yet.
    #[error("{segment} shm {} not initialized", .path.display())]
    NotInitialized {
        segment: Segment,
        path: PathBuf,
        #[source]
        detail: Detail,
    },
    /// The writer kept updating the segment, and no consistent snapshot could be read.
    #[error(transparent)]
    Contended(#[from] SegmentContended),
}

impl SegmentNotInitialized {
    /// No `segment` exists at `path`.
    pub fn not_found(segment: Segment, path: &Path) -> Self {
        SegmentNotInitialized::NotFound {
            segment,
            path: path.to_path_buf(),
        }
    }

    /// The segment the failure is about.
    #[cfg(feature = "daemon")]
    pub fn segment(&self) -> Segment {
        match self {
            SegmentNotInitialized::NotFound { segment, .. }
            | SegmentNotInitialized::InvalidPath { segment, .. }
            | SegmentNotInitialized::NotInitialized { segment, .. } => *segment,
            SegmentNotInitialized::Contended(error) => error.segment(),
        }
    }

    /// `path` cannot be used to open `segment`.
    pub fn invalid_path(segment: Segment, path: &Path) -> Self {
        SegmentNotInitialized::InvalidPath {
            segment,
            path: path.to_path_buf(),
        }
    }

    /// `segment` at `path` exists, but its writer has not initialized it yet.
    pub fn not_initialized(segment: Segment, path: &Path, detail: String) -> Self {
        SegmentNotInitialized::NotInitialized {
            segment,
            path: path.to_path_buf(),
            detail: Detail::new(detail),
        }
    }
}

#[cfg(test)]
mod test {
    use super::*;

    fn path() -> &'static Path {
        Path::new("/some/path")
    }

    #[test]
    fn display_names_segment_and_path() {
        assert_eq!(
            SegmentNotInitialized::not_found(Segment::VMClock, path()).to_string(),
            "VMClock shm /some/path not found"
        );
        assert_eq!(
            SegmentNotInitialized::invalid_path(Segment::ClockBound, path()).to_string(),
            "ClockBound shm path invalid: /some/path"
        );
        assert_eq!(
            SegmentNotInitialized::not_initialized(
                Segment::ClockBound,
                path(),
                String::from("detail")
            )
            .to_string(),
            "ClockBound shm /some/path not initialized"
        );
    }

    #[test]
    fn contended_keeps_its_message() {
        let contended = SegmentContended::new(Segment::ClockBound, path(), String::from("detail"));
        assert_eq!(
            SegmentNotInitialized::from(contended.clone()).to_string(),
            contended.to_string()
        );
    }
}
