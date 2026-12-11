//! [`Syscall`]: a system call failed while accessing a shared memory segment.
use std::path::{Path, PathBuf};

use errno::Errno;

use super::Segment;
use super::detail::Detail;

/// A system call failed while accessing a shared memory segment.
///
/// The explanation is available as the error [`source`](std::error::Error::source), and the
/// underlying OS error as the source of that.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{segment} shm {} syscall failed", .path.display())]
pub struct Syscall {
    segment: Segment,
    path: PathBuf,
    #[source]
    detail: Detail,
    errno: Errno,
}

impl Syscall {
    /// A system call on `segment` at `path` failed with `errno`.
    pub fn new(segment: Segment, path: &Path, detail: String, errno: Errno) -> Self {
        Syscall {
            segment,
            path: path.to_path_buf(),
            detail: Detail::with_errno(detail, errno),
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
        self.detail.as_str()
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
    fn display_names_segment_and_path_and_sources_are_detail_then_errno() {
        let error = Syscall::new(
            Segment::ClockBound,
            Path::new("/some/path"),
            String::from("mmap failed"),
            Errno(libc::ENOMEM),
        );
        assert_eq!(error.errno(), Errno(libc::ENOMEM));
        assert_eq!(
            error.to_string(),
            "ClockBound shm /some/path syscall failed"
        );
        let detail = error.source().expect("the detail is the source");
        assert_eq!(detail.to_string(), "mmap failed");
        assert_eq!(
            detail.source().map(ToString::to_string),
            Some(Errno(libc::ENOMEM).to_string())
        );
    }
}
