//! [`SegmentContended`]: no consistent snapshot of a shared memory segment could be read.

use std::path::{Path, PathBuf};

use super::Segment;

/// The writer kept updating a shared memory segment, and no consistent snapshot could be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("no consistent snapshot of the {segment} shared memory segment at {}: {detail}", .path.display())]
pub struct SegmentContended {
    segment: Segment,
    path: PathBuf,
    detail: String,
}

impl SegmentContended {
    /// No consistent snapshot of `segment` at `path` could be read.
    pub fn new(segment: Segment, path: &Path, detail: String) -> Self {
        SegmentContended {
            segment,
            path: path.to_path_buf(),
            detail,
        }
    }

    /// The segment that could not be read.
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
        let error = SegmentContended::new(
            Segment::ClockBound,
            Path::new("/some/path"),
            String::from("detail"),
        );
        assert_eq!(
            error.to_string(),
            "no consistent snapshot of the ClockBound shared memory segment at /some/path: detail"
        );
    }
}
