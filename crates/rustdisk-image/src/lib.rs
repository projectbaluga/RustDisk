//! Read-only access to raw virtual-disk image files.
//!
//! Read-only raw-image access and durable transaction-journal primitives.
//!
//! The raw-image reader remains read-only. The transaction journal supports
//! validated file-backed appends and recovery scanning, but does not yet replay
//! committed writes into images or provide checkpoint retirement.

pub mod journal;
pub mod transaction;

use std::error::Error;
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

use rustdisk_core::block::{BlockGeometry, BlockRange, GeometryError};

/// Failure while opening or reading a raw image.
#[derive(Debug)]
pub enum RawImageError {
    /// The operating system reported an I/O failure.
    Io(io::Error),
    /// Image geometry or requested block range is invalid.
    Geometry(GeometryError),
    /// The opened path does not refer to a regular file.
    NotRegularFile,
    /// The requested byte length cannot fit in the process address space.
    TransferTooLarge {
        /// Requested length in bytes.
        byte_length: u64,
    },
    /// Caller buffer does not exactly match the requested block range.
    BufferLengthMismatch {
        /// Required destination length.
        expected: usize,
        /// Actual destination length.
        actual: usize,
    },
}

impl fmt::Display for RawImageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "raw image I/O failed: {error}"),
            Self::Geometry(error) => write!(formatter, "invalid raw image range: {error}"),
            Self::NotRegularFile => write!(formatter, "raw image path is not a regular file"),
            Self::TransferTooLarge { byte_length } => write!(
                formatter,
                "requested transfer of {byte_length} bytes exceeds addressable buffer size"
            ),
            Self::BufferLengthMismatch { expected, actual } => write!(
                formatter,
                "destination buffer length mismatch: expected {expected} bytes, got {actual}"
            ),
        }
    }
}

impl Error for RawImageError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Geometry(error) => Some(error),
            Self::NotRegularFile
            | Self::TransferTooLarge { .. }
            | Self::BufferLengthMismatch { .. } => None,
        }
    }
}

impl From<io::Error> for RawImageError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<GeometryError> for RawImageError {
    fn from(error: GeometryError) -> Self {
        Self::Geometry(error)
    }
}

/// A read-only raw image with geometry captured at open time.
///
/// The handle provides positional reads and no methods that can mutate the
/// backing file. On Windows, the sharing mode also blocks new write/delete
/// handles while this reader remains open. On Unix, external write prevention
/// is a deployment permission and image-ownership responsibility.
#[derive(Debug)]
pub struct ReadOnlyRawImage {
    file: File,
    geometry: BlockGeometry,
}

impl ReadOnlyRawImage {
    /// Opens a regular raw-image file for reading.
    ///
    /// The supplied logical block size must divide the file length exactly.
    /// This does not pick a product-wide sector size.
    pub fn open(
        path: impl AsRef<Path>,
        logical_block_size_bytes: u32,
    ) -> Result<Self, RawImageError> {
        let file = open_read_only(path.as_ref())?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(RawImageError::NotRegularFile);
        }

        let geometry = BlockGeometry::new(metadata.len(), logical_block_size_bytes)?;
        Ok(Self { file, geometry })
    }

    /// Returns the geometry observed when the image was opened.
    #[must_use]
    pub const fn geometry(&self) -> BlockGeometry {
        self.geometry
    }

    /// Reads exactly the requested block range into an exactly sized buffer.
    ///
    /// The range is validated before any I/O. Short reads are retried until
    /// the buffer is full; an unexpected end of file is returned as an error.
    pub fn read_blocks(
        &self,
        range: BlockRange,
        destination: &mut [u8],
    ) -> Result<(), RawImageError> {
        let byte_range = self.geometry.byte_range(range)?;
        let expected =
            usize::try_from(byte_range.length()).map_err(|_| RawImageError::TransferTooLarge {
                byte_length: byte_range.length(),
            })?;

        if destination.len() != expected {
            return Err(RawImageError::BufferLengthMismatch {
                expected,
                actual: destination.len(),
            });
        }

        if expected == 0 {
            return Ok(());
        }

        read_exact_at(&self.file, destination, byte_range.offset())?;
        Ok(())
    }
}

fn open_read_only(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);

    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;

        // FILE_SHARE_READ: allow readers, but reject concurrent writers/deleters.
        options.share_mode(0x0000_0001);
    }

    options.open(path)
}

#[cfg(unix)]
fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
    use std::os::unix::fs::FileExt;

    file.read_at(buffer, offset)
}

#[cfg(windows)]
fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
    use std::os::windows::fs::FileExt;

    file.seek_read(buffer, offset)
}

#[cfg(not(any(unix, windows)))]
compile_error!("rustdisk-image currently supports Windows and Unix targets only");

fn read_exact_at(file: &File, mut buffer: &mut [u8], mut offset: u64) -> io::Result<()> {
    while !buffer.is_empty() {
        let bytes_read = read_at(file, buffer, offset)?;
        if bytes_read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "raw image ended before the requested range was read",
            ));
        }

        let advance = u64::try_from(bytes_read).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "read length cannot be represented as a file offset",
            )
        })?;
        offset = offset
            .checked_add(advance)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "file offset overflowed"))?;
        buffer = &mut buffer[bytes_read..];
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{RawImageError, ReadOnlyRawImage};
    use rustdisk_core::block::{BlockRange, GeometryError};
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    struct TempImage {
        path: PathBuf,
    }

    impl TempImage {
        fn create(contents: &[u8]) -> Self {
            let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "rustdisk-image-test-{}-{id}.img",
                std::process::id()
            ));
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .expect("create temporary image");
            file.write_all(contents).expect("write temporary image");
            drop(file);

            Self { path }
        }
    }

    impl Drop for TempImage {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.path);
        }
    }

    fn sample_image() -> (TempImage, Vec<u8>) {
        let contents: Vec<u8> = (0..4096).map(|index| (index % 251) as u8).collect();
        (TempImage::create(&contents), contents)
    }

    #[test]
    fn opens_and_reports_image_geometry() {
        let (temporary, _) = sample_image();
        let image = ReadOnlyRawImage::open(&temporary.path, 512).expect("open raw image");

        assert_eq!(image.geometry().capacity_bytes(), 4096);
        assert_eq!(image.geometry().logical_block_size_bytes(), 512);
        assert_eq!(image.geometry().capacity_blocks(), 8);
    }

    #[test]
    fn reads_exact_requested_blocks() {
        let (temporary, contents) = sample_image();
        let image = ReadOnlyRawImage::open(&temporary.path, 512).expect("open raw image");
        let mut destination = vec![0; 1024];

        image
            .read_blocks(BlockRange::new(2, 2), &mut destination)
            .expect("read block range");

        assert_eq!(destination, contents[1024..2048]);
    }

    #[test]
    fn rejects_destination_buffer_with_wrong_length() {
        let (temporary, _) = sample_image();
        let image = ReadOnlyRawImage::open(&temporary.path, 512).expect("open raw image");
        let mut destination = vec![0; 511];

        assert!(matches!(
            image.read_blocks(BlockRange::new(0, 1), &mut destination),
            Err(RawImageError::BufferLengthMismatch {
                expected: 512,
                actual: 511
            })
        ));
    }

    #[test]
    fn rejects_ranges_outside_the_image() {
        let (temporary, _) = sample_image();
        let image = ReadOnlyRawImage::open(&temporary.path, 512).expect("open raw image");
        let mut destination = vec![0; 1024];

        assert!(matches!(
            image.read_blocks(BlockRange::new(7, 2), &mut destination),
            Err(RawImageError::Geometry(
                GeometryError::RangeOutOfBounds { .. }
            ))
        ));
    }

    #[test]
    fn rejects_image_length_not_aligned_to_logical_block_size() {
        let temporary = TempImage::create(&[0; 513]);

        assert!(matches!(
            ReadOnlyRawImage::open(&temporary.path, 512),
            Err(RawImageError::Geometry(
                GeometryError::CapacityNotAligned { .. }
            ))
        ));
    }

    #[test]
    fn permits_empty_read_at_exact_end_of_image() {
        let (temporary, _) = sample_image();
        let image = ReadOnlyRawImage::open(&temporary.path, 512).expect("open raw image");

        image
            .read_blocks(BlockRange::new(8, 0), &mut [])
            .expect("empty end range");
    }

    #[test]
    fn supports_concurrent_positional_reads() {
        let (temporary, contents) = sample_image();
        let image = Arc::new(ReadOnlyRawImage::open(&temporary.path, 512).expect("open raw image"));

        let workers: Vec<_> = (0..8_u64)
            .map(|lba| {
                let image = Arc::clone(&image);
                thread::spawn(move || {
                    let mut destination = vec![0; 512];
                    image
                        .read_blocks(BlockRange::new(lba, 1), &mut destination)
                        .expect("concurrent read");
                    (lba, destination)
                })
            })
            .collect();

        for worker in workers {
            let (lba, actual) = worker.join().expect("reader thread");
            let start = (lba * 512) as usize;
            assert_eq!(actual, contents[start..start + 512]);
        }
    }
}
