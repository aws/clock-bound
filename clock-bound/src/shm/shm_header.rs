use std::mem::{MaybeUninit, size_of};
use std::sync::atomic;

use crate::shm::{ShmError, syserror};
use tracing::error;

/// The magic number that identifies a `ClockErrorBound` shared memory segment.
pub const SHM_MAGIC: [u32; 2] = [0x414D_5A4E, 0x4342_0200];

/// Version of the ClockBound shared memory segment layout that is supported by this
/// implementation of ClockBound.
pub const CLOCKBOUND_SHM_SUPPORTED_VERSION: u16 = 2_u16;
pub const CLOCKBOUND_SHM_LATEST_VERSION: u16 = 3_u16;

/// Header structure to the Shared Memory segment where the `ClockErrorBound` data is kept.
///
/// Most members are atomic types as they are subject to be updated by the ClockBound daemon.
#[repr(C, align(8))]
#[derive(Debug)]
pub struct ShmHeader {
    /// Magic number to uniquely identify the content of the memory segment.
    pub magic: [u32; 2],

    // Size of the segment that has been written to shared memory by the ShmWriter.
    pub segsize: atomic::AtomicU32,

    // Version identifying the layout of data written to the shared memory segment.
    pub version: atomic::AtomicU16,

    // Generation number incremented by the writer on every update of the shared memory segment.
    pub generation: atomic::AtomicU16,
}

impl ShmHeader {
    /// Initialize a `ShmHeader` from a file descriptor
    ///
    /// Read the content of a file, ensures it is meant to contain `ClockErrorBound` data by
    /// validating the magic number and return a valid header.
    #[expect(clippy::cast_sign_loss, reason = "guarded")]
    pub fn read(fdesc: i32) -> Result<Self, ShmError> {
        let mut header_buf: MaybeUninit<ShmHeader> = MaybeUninit::uninit();
        // SAFETY: `buf` points to `count` bytes of valid memory.
        match unsafe {
            libc::read(
                fdesc,
                header_buf.as_mut_ptr().cast(),
                size_of::<ShmHeader>(),
            )
        } {
            ret if ret < 0 => return syserror!(String::from("Failed to read SHM segment")),
            ret if (ret as usize) < size_of::<ShmHeader>() => {
                return Err(ShmError::SegmentNotInitialized(format!(
                    "SHM segment too short [{} < {}]",
                    ret,
                    size_of::<ShmHeader>(),
                )));
            }
            _ => (),
        }

        // SAFETY: we've checked the above return value to ensure header_buf
        // has been completely initialized by the previous read.
        let header = unsafe { header_buf.assume_init() };
        header.is_valid()?;

        Ok(header)
    }

    /// Check whether the magic number matches the expected one.
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "bulk expect lints. Can fix later"
    )]
    fn matches_magic(&self, magic: &[u32; 2]) -> bool {
        self.magic == *magic
    }

    /// Check whether the header version word describes a layout.
    ///
    /// The high byte of the version word is the minimum layout version and the low byte the
    /// maximum layout version (see `docs/protocol.md`). This only checks that the version word is
    /// structurally sound: the maximum version is set and the range is not inverted. The V2 layout
    /// (minimum 0, maximum 2) is structurally valid.
    ///
    /// Whether a reader supports the layout is decided by the reader itself (see
    /// `check_layout_version` in `shm/reader.rs`). Enumerating known versions here would reject
    /// backward compatible layouts written by a newer daemon (e.g. minimum 3, maximum 4).
    fn has_valid_version(&self) -> bool {
        let version = self.version.load(atomic::Ordering::Relaxed);
        let min_version = version >> 8;
        let max_version = version & 0x00ff;
        max_version != 0 && min_version <= max_version
    }

    /// Check whether the header is initialized
    fn is_initialized(&self) -> bool {
        let generation = self.generation.load(atomic::Ordering::Relaxed);
        generation > 0
    }

    /// Check whether the header is complete
    fn is_well_formed(&self) -> bool {
        let segsize = self.segsize.load(atomic::Ordering::Relaxed);
        segsize as usize >= size_of::<Self>()
    }

    /// Check whether a `ShmHeader` is valid
    fn is_valid(&self) -> Result<(), ShmError> {
        if !self.matches_magic(&SHM_MAGIC) {
            let msg = String::from("ClockBound SHM header does not have a matching magic number.");
            error!(msg);
            return Err(ShmError::SegmentMalformed(msg));
        }

        if !self.has_valid_version() {
            let msg = String::from("ClockBound SHM header does not have a valid version number.");
            error!(msg);
            return Err(ShmError::SegmentVersionNotSupported(msg));
        }

        if !self.is_initialized() {
            let msg = String::from("ClockBound SHM header is not initialized.");
            error!(msg);
            return Err(ShmError::SegmentNotInitialized(msg));
        }

        if !self.is_well_formed() {
            let msg = String::from("ClockBound SHM segment is not well formed.");
            error!(msg);
            return Err(ShmError::SegmentMalformed(msg));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use byteorder::{NativeEndian, WriteBytesExt};
    use rstest::rstest;
    use std::fs::{File, OpenOptions};
    use std::os::fd::AsRawFd;
    /// We make use of tempfile::NamedTempFile to ensure that
    /// local files that are created during a test get removed
    /// afterwards.
    use tempfile::NamedTempFile;

    /// Segment size matching exactly the size of a `ShmHeader`.
    const SEGSIZE: u32 = 16;
    /// Version word of the V3 layout (min=3, max=3).
    const VERSION_V3: u16 = 0x0303;
    /// An even, non-zero generation.
    const GENERATION: u16 = 2;

    /// Write a header with the given fields to a temporary file and read it back with
    /// `ShmHeader::read`.
    fn write_and_read(
        magic: [u32; 2],
        segsize: u32,
        version: u16,
        generation: u16,
    ) -> Result<ShmHeader, ShmError> {
        let tempfile = NamedTempFile::new().expect("create clockbound file failed");
        let temppath = tempfile.into_temp_path();
        let mut file = OpenOptions::new()
            .write(true)
            .open(&temppath)
            .expect("open clockbound file failed");
        file.write_u32::<NativeEndian>(magic[0])
            .expect("Write failed magic_0");
        file.write_u32::<NativeEndian>(magic[1])
            .expect("Write failed magic_1");
        file.write_u32::<NativeEndian>(segsize)
            .expect("Write failed segsize");
        file.write_u16::<NativeEndian>(version)
            .expect("Write failed version");
        file.write_u16::<NativeEndian>(generation)
            .expect("Write failed generation");
        file.sync_all().expect("Sync to disk failed");

        // The file is closed when dropped, after `ShmHeader::read` is done with its descriptor.
        let file = File::open(&temppath).expect("open clockbound file for reading failed");
        ShmHeader::read(file.as_raw_fd())
    }

    /// Assert that a file containing a valid header produces a valid ShmHeader
    #[test]
    fn valid() {
        let header = write_and_read(SHM_MAGIC, SEGSIZE, VERSION_V3, 99).expect("SHM header read");

        assert_eq!(header.magic, SHM_MAGIC);
        assert_eq!(header.segsize.into_inner(), SEGSIZE);
        assert_eq!(header.version.into_inner(), VERSION_V3);
        assert_eq!(header.generation.into_inner(), 99);
    }

    /// Assert that a file with a bad magic returns an error
    #[test]
    fn bad_magic() {
        let header = write_and_read([0xdead_beef, 0x0bad_cafe], SEGSIZE, VERSION_V3, GENERATION);

        assert!(matches!(header, Err(ShmError::SegmentMalformed(_))));
    }

    /// Assert that a segment size smaller than the header returns an error
    #[test]
    fn bad_segsize() {
        let header = write_and_read(SHM_MAGIC, 4, VERSION_V3, GENERATION);

        assert!(matches!(header, Err(ShmError::SegmentMalformed(_))));
    }

    /// Assert that a file with a generation number of 0 returns an error
    #[test]
    fn bad_generation() {
        let header = write_and_read(SHM_MAGIC, SEGSIZE, VERSION_V3, 0);

        assert!(matches!(header, Err(ShmError::SegmentNotInitialized(_))));
    }

    /// Assert that the header accepts any structurally valid version word, including backward
    /// compatible layouts newer than this implementation knows. Which layouts a reader supports is
    /// checked by the reader, not the header.
    #[rstest]
    #[case::v2(0x0002)]
    #[case::v3(0x0303)]
    #[case::backward_compatible_v4(0x0304)]
    #[case::backward_compatible_max(0x03ff)]
    #[case::not_compatible_v4(0x0404)]
    fn accepts_structurally_valid_version(#[case] version: u16) {
        let header =
            write_and_read(SHM_MAGIC, SEGSIZE, version, GENERATION).expect("SHM header read");

        assert_eq!(header.version.into_inner(), version);
    }

    /// Assert that the header rejects version words that describe no layout: no maximum version or
    /// a minimum version above the maximum version.
    #[rstest]
    #[case::zero(0x0000)]
    #[case::no_max(0x0300)]
    #[case::no_max_high_min(0xff00)]
    #[case::inverted(0x0302)]
    #[case::inverted_v4(0x0403)]
    #[case::inverted_large(9999)] // 0x270f: min 39, max 15
    fn rejects_structurally_invalid_version(#[case] version: u16) {
        let header = write_and_read(SHM_MAGIC, SEGSIZE, version, GENERATION);

        assert!(matches!(
            header,
            Err(ShmError::SegmentVersionNotSupported(_))
        ));
    }
}
