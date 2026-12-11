//! [`SegmentContended`]: no consistent snapshot of a shared memory segment could be read.

use std::path::{Path, PathBuf};

use super::Segment;
use super::detail::Detail;

/// The writer kept updating a shared memory segment, and no consistent snapshot could be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("no consistent snapshot of {segment} shm {}", .path.display())]
pub struct SegmentContended {
    segment: Segment,
    path: PathBuf,
    #[source]
    detail: Detail,
}

impl SegmentContended {
    /// No consistent snapshot of `segment` at `path` could be read.
    pub fn new(segment: Segment, path: &Path, detail: String) -> Self {
        SegmentContended {
            segment,
            path: path.to_path_buf(),
            detail: Detail::new(detail),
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
        self.detail.as_str()
    }
}

#[cfg(test)]
mod test {
    use std::error::Error as _;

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
            "no consistent snapshot of ClockBound shm /some/path"
        );
        assert_eq!(
            error.source().map(ToString::to_string).as_deref(),
            Some("detail")
        );
    }
}
