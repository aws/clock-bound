//! [`SegmentMalformed`]: a shared memory segment content cannot be used.
use std::path::{Path, PathBuf};

use super::Segment;
use super::detail::Detail;

/// A shared memory segment content cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{segment} shm {} malformed", .path.display())]
pub struct SegmentMalformed {
    segment: Segment,
    path: PathBuf,
    #[source]
    detail: Detail,
}

impl SegmentMalformed {
    /// The content of `segment` at `path` cannot be used.
    pub fn new(segment: Segment, path: &Path, detail: String) -> Self {
        SegmentMalformed {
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
        let error = SegmentMalformed::new(
            Segment::VMClock,
            Path::new("/some/path"),
            String::from("bad magic"),
        );
        assert_eq!(error.to_string(), "VMClock shm /some/path malformed");
        assert_eq!(
            error.source().map(ToString::to_string).as_deref(),
            Some("bad magic")
        );
        assert_eq!(error.detail(), "bad magic");
    }
}
