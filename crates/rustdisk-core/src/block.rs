//! Validated virtual block-device geometry and LBA-to-byte range mapping.
//!
//! These primitives validate address arithmetic only. They do not perform
//! storage I/O and do not select a fixed logical sector size for the product.

use std::error::Error;
use std::fmt;

/// Geometry validation or block-range conversion failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeometryError {
    /// A virtual disk must have a non-zero capacity.
    ZeroCapacity,
    /// A logical block must contain at least one byte.
    ZeroLogicalBlockSize,
    /// The capacity is not an exact multiple of the logical block size.
    CapacityNotAligned {
        /// Capacity of the virtual disk in bytes.
        capacity_bytes: u64,
        /// Logical block size in bytes.
        logical_block_size_bytes: u32,
    },
    /// Adding the start LBA and block count overflowed u64.
    LbaRangeOverflow,
    /// The requested range extends beyond the end of the virtual disk.
    RangeOutOfBounds {
        /// First logical block in the requested range.
        start_lba: u64,
        /// Number of logical blocks requested.
        block_count: u64,
        /// Number of logical blocks in the virtual disk.
        capacity_blocks: u64,
    },
    /// Converting the starting LBA to a byte offset overflowed u64.
    ByteOffsetOverflow,
    /// Converting the block count to a byte length overflowed u64.
    ByteLengthOverflow,
}

impl fmt::Display for GeometryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroCapacity => write!(formatter, "virtual disk capacity must be non-zero"),
            Self::ZeroLogicalBlockSize => {
                write!(formatter, "logical block size must be non-zero")
            }
            Self::CapacityNotAligned {
                capacity_bytes,
                logical_block_size_bytes,
            } => write!(
                formatter,
                "capacity ({capacity_bytes} bytes) is not aligned to logical block size ({logical_block_size_bytes} bytes)"
            ),
            Self::LbaRangeOverflow => write!(formatter, "LBA range arithmetic overflowed"),
            Self::RangeOutOfBounds {
                start_lba,
                block_count,
                capacity_blocks,
            } => write!(
                formatter,
                "block range starting at LBA {start_lba} with {block_count} blocks exceeds capacity of {capacity_blocks} blocks"
            ),
            Self::ByteOffsetOverflow => write!(formatter, "byte offset arithmetic overflowed"),
            Self::ByteLengthOverflow => write!(formatter, "byte length arithmetic overflowed"),
        }
    }
}

impl Error for GeometryError {}

/// Capacity and logical block size for one virtual block device.
///
/// The logical block size is intentionally configurable. The constructor does
/// not impose a product-wide 512-byte or 4096-byte sector decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockGeometry {
    capacity_bytes: u64,
    logical_block_size_bytes: u32,
}

impl BlockGeometry {
    /// Creates validated geometry.
    ///
    /// Capacity must be non-zero and exactly divisible by the logical block
    /// size. Sector sizes remain a caller/product compatibility decision.
    pub fn new(
        capacity_bytes: u64,
        logical_block_size_bytes: u32,
    ) -> Result<Self, GeometryError> {
        if capacity_bytes == 0 {
            return Err(GeometryError::ZeroCapacity);
        }
        if logical_block_size_bytes == 0 {
            return Err(GeometryError::ZeroLogicalBlockSize);
        }
        if capacity_bytes % u64::from(logical_block_size_bytes) != 0 {
            return Err(GeometryError::CapacityNotAligned {
                capacity_bytes,
                logical_block_size_bytes,
            });
        }

        Ok(Self {
            capacity_bytes,
            logical_block_size_bytes,
        })
    }

    /// Returns the total device capacity in bytes.
    #[must_use]
    pub const fn capacity_bytes(self) -> u64 {
        self.capacity_bytes
    }

    /// Returns the logical block size in bytes.
    #[must_use]
    pub const fn logical_block_size_bytes(self) -> u32 {
        self.logical_block_size_bytes
    }

    /// Returns the number of logical blocks in the device.
    #[must_use]
    pub const fn capacity_blocks(self) -> u64 {
        self.capacity_bytes / self.logical_block_size_bytes as u64
    }

    /// Converts a logical block range to a checked byte range.
    ///
    /// Empty ranges are accepted when their starting LBA is at or before the
    /// end of the device. Non-empty ranges must fit entirely within capacity.
    pub fn byte_range(self, range: BlockRange) -> Result<ByteRange, GeometryError> {
        let end_lba = range
            .start_lba
            .checked_add(range.block_count)
            .ok_or(GeometryError::LbaRangeOverflow)?;

        let capacity_blocks = self.capacity_blocks();
        if end_lba > capacity_blocks {
            return Err(GeometryError::RangeOutOfBounds {
                start_lba: range.start_lba,
                block_count: range.block_count,
                capacity_blocks,
            });
        }

        let offset = range
            .start_lba
            .checked_mul(u64::from(self.logical_block_size_bytes))
            .ok_or(GeometryError::ByteOffsetOverflow)?;
        let length = range
            .block_count
            .checked_mul(u64::from(self.logical_block_size_bytes))
            .ok_or(GeometryError::ByteLengthOverflow)?;

        Ok(ByteRange { offset, length })
    }
}

/// A half-open range of logical blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockRange {
    start_lba: u64,
    block_count: u64,
}

impl BlockRange {
    /// Creates a block range. Capacity validation occurs in
    /// BlockGeometry::byte_range.
    #[must_use]
    pub const fn new(start_lba: u64, block_count: u64) -> Self {
        Self {
            start_lba,
            block_count,
        }
    }

    /// Returns the first logical block.
    #[must_use]
    pub const fn start_lba(self) -> u64 {
        self.start_lba
    }

    /// Returns the number of logical blocks.
    #[must_use]
    pub const fn block_count(self) -> u64 {
        self.block_count
    }
}

/// A half-open range of bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    offset: u64,
    length: u64,
}

impl ByteRange {
    /// Returns the starting byte offset.
    #[must_use]
    pub const fn offset(self) -> u64 {
        self.offset
    }

    /// Returns the byte length.
    #[must_use]
    pub const fn length(self) -> u64 {
        self.length
    }
}

#[cfg(test)]
mod tests {
    use super::{BlockGeometry, BlockRange, GeometryError};

    fn geometry() -> BlockGeometry {
        BlockGeometry::new(16 * 1024, 512).expect("valid test geometry")
    }

    #[test]
    fn computes_capacity_in_logical_blocks() {
        let disk = geometry();

        assert_eq!(disk.capacity_bytes(), 16 * 1024);
        assert_eq!(disk.logical_block_size_bytes(), 512);
        assert_eq!(disk.capacity_blocks(), 32);
    }

    #[test]
    fn converts_lba_range_to_byte_range() {
        let bytes = geometry()
            .byte_range(BlockRange::new(3, 4))
            .expect("range should fit");

        assert_eq!(bytes.offset(), 3 * 512);
        assert_eq!(bytes.length(), 4 * 512);
    }

    #[test]
    fn allows_the_last_block() {
        let bytes = geometry()
            .byte_range(BlockRange::new(31, 1))
            .expect("last block should fit");

        assert_eq!(bytes.offset(), 31 * 512);
        assert_eq!(bytes.length(), 512);
    }

    #[test]
    fn allows_empty_range_at_device_end() {
        let bytes = geometry()
            .byte_range(BlockRange::new(32, 0))
            .expect("empty end range should fit");

        assert_eq!(bytes.offset(), 16 * 1024);
        assert_eq!(bytes.length(), 0);
    }

    #[test]
    fn rejects_zero_capacity() {
        assert_eq!(
            BlockGeometry::new(0, 512),
            Err(GeometryError::ZeroCapacity)
        );
    }

    #[test]
    fn rejects_zero_logical_block_size() {
        assert_eq!(
            BlockGeometry::new(4096, 0),
            Err(GeometryError::ZeroLogicalBlockSize)
        );
    }

    #[test]
    fn rejects_capacity_not_aligned_to_logical_block_size() {
        assert_eq!(
            BlockGeometry::new(4097, 512),
            Err(GeometryError::CapacityNotAligned {
                capacity_bytes: 4097,
                logical_block_size_bytes: 512,
            })
        );
    }

    #[test]
    fn rejects_range_past_end_of_device() {
        assert_eq!(
            geometry().byte_range(BlockRange::new(31, 2)),
            Err(GeometryError::RangeOutOfBounds {
                start_lba: 31,
                block_count: 2,
                capacity_blocks: 32,
            })
        );
    }

    #[test]
    fn rejects_lba_addition_overflow() {
        assert_eq!(
            geometry().byte_range(BlockRange::new(u64::MAX, 1)),
            Err(GeometryError::LbaRangeOverflow)
        );
    }

    #[test]
    fn rejects_empty_range_beyond_device_end() {
        assert!(matches!(
            geometry().byte_range(BlockRange::new(33, 0)),
            Err(GeometryError::RangeOutOfBounds { .. })
        ));
    }
}
