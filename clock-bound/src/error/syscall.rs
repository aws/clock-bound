//! [`Syscall`]: a system call failed while accessing a shared memory segment.
use std::path::{Path, PathBuf};

use errno::Errno;

use super::Segment;

/// A system call failed while accessing a shared memory segment.
///
/// The underlying OS error is available as the error [`source`](std::error::Error::source).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{segment} shared memory segment at {}: {detail}", .path.display())]
pub struct Syscall {
    segment: Segment,
    path: PathBuf,
    detail: String,
    #[source]
    errno: Errno,
}

impl Syscall {
    /// A system call on `segment` at `path` failed with `errno`.
    pub fn new(segment: Segment, path: &Path, detail: String, errno: Errno) -> Self {
        Syscall {
            segment,
            path: path.to_path_buf(),
            detail,
            errno,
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

    /// The errno the system call failed with.
    pub fn errno(&self) -> Errno {
        self.errno
    }
}

#[cfg(test)]
mod test {
    use std::error::Error as _;

    use super::*;

    #[test]
    fn display_names_segment_and_path_and_source_is_errno() {
        let error = Syscall::new(
            Segment::ClockBound,
            Path::new("/some/path"),
            String::from("mmap failed"),
            Errno(libc::ENOMEM),
        );
        assert_eq!(error.errno(), Errno(libc::ENOMEM));
        assert_eq!(
            error.to_string(),
            "ClockBound shared memory segment at /some/path: mmap failed"
        );
        assert_eq!(
            error.source().map(ToString::to_string),
            Some(Errno(libc::ENOMEM).to_string())
        );
    }
}
