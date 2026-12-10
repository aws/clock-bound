//! [`SegmentMalformed`]: a shared memory segment content cannot be used.
use std::path::{Path, PathBuf};

use super::Segment;

/// A shared memory segment content cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{segment} shared memory segment at {} is malformed: {detail}", .path.display())]
pub struct SegmentMalformed {
    segment: Segment,
    path: PathBuf,
    detail: String,
}

impl SegmentMalformed {
    /// The content of `segment` at `path` cannot be used.
    pub fn new(segment: Segment, path: &Path, detail: String) -> Self {
        SegmentMalformed {
            segment,
            path: path.to_path_buf(),
            detail,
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
        &self.detail
    }
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn display_names_segment_and_path() {
        let error = SegmentMalformed::new(
            Segment::VMClock,
            Path::new("/some/path"),
            String::from("bad magic"),
        );
        assert_eq!(
            error.to_string(),
            "VMClock shared memory segment at /some/path is malformed: bad magic"
        );
    }
}
