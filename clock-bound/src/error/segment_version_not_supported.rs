//! [`SegmentVersionNotSupported`]: a shared memory segment holds an unsupported version.
use std::path::{Path, PathBuf};

use super::Segment;
use super::detail::Detail;

/// A shared memory segment holds a version this client does not support.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{segment} shm {} version not supported", .path.display())]
pub struct SegmentVersionNotSupported {
    segment: Segment,
    path: PathBuf,
    #[source]
    detail: Detail,
}

impl SegmentVersionNotSupported {
    /// `segment` at `path` holds a version this client does not support.
    pub fn new(segment: Segment, path: &Path, detail: String) -> Self {
        SegmentVersionNotSupported {
            segment,
            path: path.to_path_buf(),
            detail: Detail::new(detail),
        }
    }

    /// The segment the failure is about.
    pub fn segment(&self) -> Segment {
        self.segment
    }

    /// The path of the segment.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Details about the failure.
    pub fn detail(&self) -> &str {
        self.detail.as_str()
    }
}

#[cfg(test)]
mod test {
    use std::error::Error as _;

    use super::*;

    #[test]
    fn display_names_segment_and_path() {
        let error = SegmentVersionNotSupported::new(
            Segment::ClockBound,
            Path::new("/some/path"),
            String::from("layout version 2"),
        );
        assert_eq!(
            error.to_string(),
            "ClockBound shm /some/path version not supported"
        );
        assert_eq!(
            error.source().map(ToString::to_string).as_deref(),
            Some("layout version 2")
        );
    }
}
