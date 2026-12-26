//! Per-client copy-on-write disks backed by an immutable shared base image.
//!
//! Each client owns a separate overlay image and transaction journal. Reads
//! fall back to the base image for blocks that have never been written to the
//! overlay. Overlay writes are full logical blocks and are journaled before
//! becoming visible.

use crate::writable::JournaledRawImage;
use crate::{RawImageError, ReadOnlyRawImage};
use rustdisk_core::block::BlockRange;
use std::collections::HashSet;
use std::error::Error;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

/// Whether a client overlay survives closing the disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayMode {
    /// Keep overlay and journal files after the disk is closed.
    Persistent,
    /// Create new overlay files and remove them when the disk is closed.
    Disposable,
}

/// Errors returned by a copy-on-write disk.
#[derive(Debug)]
pub enum CowDiskError {
    /// Underlying image access failed.
    Image(RawImageError),
    /// Journal-backed overlay access failed.
    Journal(crate::transaction::TransactionError),
    /// Filesystem operation failed.
    Io(io::Error),
    /// Base image and overlay geometry do not match.
    GeometryMismatch,
    /// A write is not an exact number of logical blocks.
    UnalignedWrite,
    /// Requested block range is outside the disk.
    RangeOutOfBounds,
    /// Read buffer does not match the requested block count.
    BufferLengthMismatch { expected: usize, actual: usize },
    /// Overlay or journal already exists in disposable mode.
    DisposablePathExists,
    /// Block size is zero or cannot be represented.
    InvalidBlockSize,
    /// Base, overlay, and journal paths must identify separate files.
    AliasedPaths,
    /// A prior write or recovery error left the live overlay state uncertain.
    /// The disk must be reopened before it can be accessed again.
    Poisoned,
}

impl fmt::Display for CowDiskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "copy-on-write disk error: {self:?}")
    }
}

impl Error for CowDiskError {}

impl From<io::Error> for CowDiskError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<RawImageError> for CowDiskError {
    fn from(value: RawImageError) -> Self {
        Self::Image(value)
    }
}

impl From<crate::transaction::TransactionError> for CowDiskError {
    fn from(value: crate::transaction::TransactionError) -> Self {
        Self::Journal(value)
    }
}

/// One client's virtual disk, layered over a shared read-only base image.
pub struct CowDisk {
    base: ReadOnlyRawImage,
    overlay: Option<JournaledRawImage>,
    overlay_path: PathBuf,
    journal_path: PathBuf,
    block_size: usize,
    logical_block_size_bytes: u32,
    capacity_blocks: u64,
    modified_blocks: HashSet<u64>,
    poisoned: bool,
    mode: OverlayMode,
}

impl CowDisk {
    /// Opens a client's COW disk. In persistent mode, missing overlay files
    /// are initialized; in disposable mode, both paths must be new.
    pub fn open(
        base_path: impl AsRef<Path>,
        overlay_path: impl AsRef<Path>,
        journal_path: impl AsRef<Path>,
        logical_block_size_bytes: u32,
        mode: OverlayMode,
    ) -> Result<Self, CowDiskError> {
        let block_size = usize::try_from(logical_block_size_bytes)
            .map_err(|_| CowDiskError::InvalidBlockSize)?;
        if block_size == 0 {
            return Err(CowDiskError::InvalidBlockSize);
        }

        let base_path = base_path.as_ref();
        let overlay_path = overlay_path.as_ref().to_path_buf();
        let journal_path = journal_path.as_ref().to_path_buf();
        let base_identity = normalized_path(base_path)?;
        let overlay_identity = normalized_path(&overlay_path)?;
        let journal_identity = normalized_path(&journal_path)?;
        if base_identity == overlay_identity
            || base_identity == journal_identity
            || overlay_identity == journal_identity
        {
            return Err(CowDiskError::AliasedPaths);
        }

        let base = ReadOnlyRawImage::open(base_path, logical_block_size_bytes)?;
        let capacity_blocks = base.geometry().capacity_blocks();

        if mode == OverlayMode::Disposable && (overlay_path.exists() || journal_path.exists()) {
            return Err(CowDiskError::DisposablePathExists);
        }

        if !overlay_path.exists() {
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&overlay_path)?;
            file.set_len(base.geometry().capacity_bytes())?;
            file.sync_all()?;
        }

        let overlay_metadata = fs::metadata(&overlay_path)?;
        if !overlay_metadata.is_file() || overlay_metadata.len() != base.geometry().capacity_bytes()
        {
            return Err(CowDiskError::GeometryMismatch);
        }

        let overlay_capacity_bytes = capacity_blocks
            .checked_mul(u64::from(logical_block_size_bytes))
            .ok_or(CowDiskError::RangeOutOfBounds)?;
        let overlay = JournaledRawImage::open_with_validator(
            &overlay_path,
            &journal_path,
            |capacity_bytes, transactions| {
                if capacity_bytes != overlay_capacity_bytes {
                    return Err(
                        crate::transaction::TransactionError::ImageRangeOutOfBounds {
                            byte_offset: 0,
                            byte_length: overlay_capacity_bytes,
                            capacity_bytes,
                        },
                    );
                }
                for transaction in transactions {
                    for write in &transaction.writes {
                        let byte_length = u64::try_from(write.payload.len())
                            .map_err(|_| crate::transaction::TransactionError::LengthOverflow)?;
                        let end = write
                            .byte_offset
                            .checked_add(byte_length)
                            .ok_or(crate::transaction::TransactionError::LengthOverflow)?;
                        if write.byte_offset % u64::from(logical_block_size_bytes) != 0
                            || write.payload.is_empty()
                            || write.payload.len() % block_size != 0
                        {
                            return Err(crate::transaction::TransactionError::InvalidRecordShape);
                        }
                        if end > capacity_bytes {
                            return Err(
                                crate::transaction::TransactionError::ImageRangeOutOfBounds {
                                    byte_offset: write.byte_offset,
                                    byte_length,
                                    capacity_bytes,
                                },
                            );
                        }
                    }
                }
                Ok(())
            },
        )?;
        // The journal lock is now held. Reconstruct the block-presence map
        // from the prevalidated transactions returned by the recovery open.
        let mut modified_blocks = HashSet::new();
        for transaction in overlay.recovered_transactions() {
            for write in &transaction.writes {
                if write.byte_offset % u64::from(logical_block_size_bytes) != 0
                    || write.payload.is_empty()
                    || write.payload.len() % block_size != 0
                {
                    return Err(CowDiskError::UnalignedWrite);
                }
                let start_block = write.byte_offset / u64::from(logical_block_size_bytes);
                let block_count = u64::try_from(write.payload.len() / block_size)
                    .map_err(|_| CowDiskError::RangeOutOfBounds)?;
                let end_block = start_block
                    .checked_add(block_count)
                    .ok_or(CowDiskError::RangeOutOfBounds)?;
                if end_block > capacity_blocks {
                    return Err(CowDiskError::RangeOutOfBounds);
                }
                modified_blocks.extend(start_block..end_block);
            }
        }

        Ok(Self {
            base,
            overlay: Some(overlay),
            overlay_path,
            journal_path,
            block_size,
            logical_block_size_bytes,
            capacity_blocks,
            modified_blocks,
            poisoned: false,
            mode,
        })
    }

    /// Returns the virtual disk capacity in logical blocks.
    #[must_use]
    pub const fn capacity_blocks(&self) -> u64 {
        self.capacity_blocks
    }

    /// Returns the logical block size in bytes.
    #[must_use]
    pub const fn logical_block_size_bytes(&self) -> u32 {
        self.logical_block_size_bytes
    }

    /// Reads blocks from this client view, falling back to the shared base.
    pub fn read_blocks(
        &self,
        range: BlockRange,
        destination: &mut [u8],
    ) -> Result<(), CowDiskError> {
        if self.poisoned {
            return Err(CowDiskError::Poisoned);
        }

        let end = range
            .start_lba()
            .checked_add(range.block_count())
            .ok_or(CowDiskError::RangeOutOfBounds)?;
        if end > self.capacity_blocks {
            return Err(CowDiskError::RangeOutOfBounds);
        }
        let expected = usize::try_from(range.block_count())
            .ok()
            .and_then(|count| count.checked_mul(self.block_size))
            .ok_or(CowDiskError::RangeOutOfBounds)?;
        if destination.len() != expected {
            return Err(CowDiskError::BufferLengthMismatch {
                expected,
                actual: destination.len(),
            });
        }

        for index in 0..range.block_count() {
            let block = range.start_lba() + index;
            let offset = usize::try_from(index)
                .map_err(|_| CowDiskError::RangeOutOfBounds)?
                .checked_mul(self.block_size)
                .ok_or(CowDiskError::RangeOutOfBounds)?;
            let target = &mut destination[offset..offset + self.block_size];
            if self.modified_blocks.contains(&block) {
                self.overlay
                    .as_ref()
                    .ok_or(CowDiskError::GeometryMismatch)?
                    .read_bytes(block * self.block_size as u64, target)?;
            } else {
                self.base.read_blocks(BlockRange::new(block, 1), target)?;
            }
        }
        Ok(())
    }

    /// Writes one or more complete logical blocks to this client's overlay.
    pub fn write_blocks(&mut self, start_block: u64, payload: &[u8]) -> Result<(), CowDiskError> {
        if self.poisoned {
            return Err(CowDiskError::Poisoned);
        }
        if payload.is_empty() || payload.len() % self.block_size != 0 {
            return Err(CowDiskError::UnalignedWrite);
        }
        let count = u64::try_from(payload.len() / self.block_size)
            .map_err(|_| CowDiskError::RangeOutOfBounds)?;
        let end = start_block
            .checked_add(count)
            .ok_or(CowDiskError::RangeOutOfBounds)?;
        if end > self.capacity_blocks {
            return Err(CowDiskError::RangeOutOfBounds);
        }

        let byte_offset = start_block
            .checked_mul(self.block_size as u64)
            .ok_or(CowDiskError::RangeOutOfBounds)?;

        // Commit the complete SCSI/COW write as one journal transaction. This
        // prevents a failed multi-block command from exposing only a prefix.
        let write_result = self
            .overlay
            .as_ref()
            .ok_or(CowDiskError::GeometryMismatch)?
            .write_bytes(byte_offset, payload);
        if let Err(error) = write_result {
            // The journal commit may be durable even when applying it to the
            // overlay fails. Do not let this live object fall back to stale
            // base-image data; close it and reopen so recovery can decide.
            self.poisoned = true;
            return Err(error.into());
        }

        for index in 0..count {
            self.modified_blocks.insert(start_block + index);
        }
        Ok(())
    }
}

fn normalized_path(path: &Path) -> io::Result<PathBuf> {
    if path.exists() {
        return fs::canonicalize(path);
    }

    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "storage path must name a file")
    })?;
    Ok(fs::canonicalize(parent)?.join(file_name))
}

impl Drop for CowDisk {
    fn drop(&mut self) {
        if self.mode == OverlayMode::Disposable {
            // Release the journal lock before removing files (required on Windows).
            drop(self.overlay.take());
            let _ = fs::remove_file(&self.journal_path);
            let _ = fs::remove_file(&self.overlay_path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CowDisk, OverlayMode};
    use rustdisk_core::block::BlockRange;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct Files {
        base: PathBuf,
        overlay: PathBuf,
        journal: PathBuf,
    }
    impl Files {
        fn new() -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let stem = format!("rustdisk-cow-{}-{id}", std::process::id());
            let root = std::env::temp_dir();
            let base = root.join(format!("{stem}.base"));
            let overlay = root.join(format!("{stem}.overlay"));
            let journal = root.join(format!("{stem}.journal"));
            fs::write(&base, vec![0x31; 4096]).expect("create base");
            Self {
                base,
                overlay,
                journal,
            }
        }
    }
    impl Drop for Files {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.base);
            let _ = fs::remove_file(&self.overlay);
            let _ = fs::remove_file(&self.journal);
        }
    }

    #[test]
    fn reads_from_base_until_client_writes_overlay() {
        let files = Files::new();
        let mut disk = CowDisk::open(
            &files.base,
            &files.overlay,
            &files.journal,
            512,
            OverlayMode::Persistent,
        )
        .expect("open COW disk");
        let mut block = vec![0; 512];
        disk.read_blocks(BlockRange::new(2, 1), &mut block)
            .expect("base fallback");
        assert_eq!(block, vec![0x31; 512]);

        disk.write_blocks(2, &vec![0xA7; 512])
            .expect("write overlay");
        disk.read_blocks(BlockRange::new(2, 1), &mut block)
            .expect("read overlay");
        assert_eq!(block, vec![0xA7; 512]);
        disk.read_blocks(BlockRange::new(3, 1), &mut block)
            .expect("unmodified base");
        assert_eq!(block, vec![0x31; 512]);
        assert_eq!(
            fs::read(&files.base).expect("read shared base"),
            vec![0x31; 4096]
        );
    }

    #[test]
    fn multi_block_write_is_recorded_as_one_recoverable_transaction() {
        let files = Files::new();
        {
            let mut disk = CowDisk::open(
                &files.base,
                &files.overlay,
                &files.journal,
                512,
                OverlayMode::Persistent,
            )
            .expect("open COW disk");
            disk.write_blocks(2, &[0xA2; 1024])
                .expect("write two blocks");
        }

        let journal = fs::read(&files.journal).expect("read transaction journal");
        let scan = crate::transaction::scan_transactions(&journal).expect("scan journal");
        assert_eq!(scan.committed.len(), 1);
        assert_eq!(scan.committed[0].writes.len(), 1);
        assert_eq!(scan.committed[0].writes[0].byte_offset, 1024);
        assert_eq!(scan.committed[0].writes[0].payload, vec![0xA2; 1024]);

        let recovered = CowDisk::open(
            &files.base,
            &files.overlay,
            &files.journal,
            512,
            OverlayMode::Persistent,
        )
        .expect("recover COW disk");
        let mut blocks = [0; 1024];
        recovered
            .read_blocks(BlockRange::new(2, 2), &mut blocks)
            .expect("read recovered blocks");
        assert_eq!(blocks, [0xA2; 1024]);
    }

    #[test]
    fn write_failure_poisons_the_live_disk_until_recovery_on_reopen() {
        let files = Files::new();
        let backup = files.overlay.with_extension("overlay-backup");
        let mut disk = CowDisk::open(
            &files.base,
            &files.overlay,
            &files.journal,
            512,
            OverlayMode::Persistent,
        )
        .expect("open COW disk");

        // Force the journal commit to succeed but the subsequent overlay
        // replay to fail because the backing path is temporarily unavailable.
        fs::rename(&files.overlay, &backup).expect("hide overlay image");
        assert!(matches!(
            disk.write_blocks(1, &[0xE7; 512]),
            Err(super::CowDiskError::Journal(_))
        ));

        let mut block = [0; 512];
        assert!(matches!(
            disk.read_blocks(BlockRange::new(1, 1), &mut block),
            Err(super::CowDiskError::Poisoned)
        ));
        assert!(matches!(
            disk.write_blocks(2, &[0xA8; 512]),
            Err(super::CowDiskError::Poisoned)
        ));

        drop(disk);
        fs::rename(&backup, &files.overlay).expect("restore overlay image");

        let recovered = CowDisk::open(
            &files.base,
            &files.overlay,
            &files.journal,
            512,
            OverlayMode::Persistent,
        )
        .expect("reopen and recover COW disk");
        let mut recovered_block = [0; 512];
        recovered
            .read_blocks(BlockRange::new(1, 1), &mut recovered_block)
            .expect("read recovered overlay block");
        assert_eq!(recovered_block, [0xE7; 512]);
    }

    #[test]
    fn malformed_recovery_write_is_rejected_before_overlay_mutation() {
        let files = Files::new();
        fs::write(&files.overlay, vec![0; 4096]).expect("create empty overlay");
        {
            let (journal, _) = crate::transaction::FileTransactionJournal::open(&files.journal)
                .expect("open transaction journal");
            journal
                .append_transaction(
                    9001,
                    &[crate::transaction::TransactionWrite {
                        byte_offset: 1,
                        payload: vec![0xD4; 512],
                    }],
                )
                .expect("append deliberately misaligned transaction");
        }

        assert!(matches!(
            CowDisk::open(
                &files.base,
                &files.overlay,
                &files.journal,
                512,
                OverlayMode::Persistent,
            ),
            Err(super::CowDiskError::Journal(
                crate::transaction::TransactionError::InvalidRecordShape
            ))
        ));
        assert_eq!(
            fs::read(&files.overlay).expect("read untouched overlay"),
            vec![0; 4096]
        );
    }

    #[test]
    fn rejects_paths_that_alias_the_shared_base() {
        let files = Files::new();
        assert!(matches!(
            CowDisk::open(
                &files.base,
                &files.base,
                &files.journal,
                512,
                OverlayMode::Persistent,
            ),
            Err(super::CowDiskError::AliasedPaths)
        ));
    }

    #[test]
    fn clients_have_independent_overlays_and_persistent_recovery() {
        let files = Files::new();
        {
            let mut first = CowDisk::open(
                &files.base,
                &files.overlay,
                &files.journal,
                512,
                OverlayMode::Persistent,
            )
            .expect("open first client");
            first
                .write_blocks(1, &vec![0xE1; 512])
                .expect("write first client");
        }

        let second_overlay = files.overlay.with_extension("second");
        let second_journal = files.journal.with_extension("second-journal");
        {
            let second = CowDisk::open(
                &files.base,
                &second_overlay,
                &second_journal,
                512,
                OverlayMode::Persistent,
            )
            .expect("open second client");
            let mut block = vec![0; 512];
            second
                .read_blocks(BlockRange::new(1, 1), &mut block)
                .expect("read second client");
            assert_eq!(block, vec![0x31; 512]);
        }
        {
            let recovered = CowDisk::open(
                &files.base,
                &files.overlay,
                &files.journal,
                512,
                OverlayMode::Persistent,
            )
            .expect("recover first client");
            let mut block = vec![0; 512];
            recovered
                .read_blocks(BlockRange::new(1, 1), &mut block)
                .expect("read recovered overlay");
            assert_eq!(block, vec![0xE1; 512]);
        }
        let _ = fs::remove_file(second_overlay);
        let _ = fs::remove_file(second_journal);
    }

    #[test]
    fn disposable_overlay_is_removed_after_close() {
        let files = Files::new();
        {
            let _disk = CowDisk::open(
                &files.base,
                &files.overlay,
                &files.journal,
                512,
                OverlayMode::Disposable,
            )
            .expect("open disposable disk");
            assert!(files.overlay.exists());
            assert!(files.journal.exists());
        }
        assert!(!files.overlay.exists());
        assert!(!files.journal.exists());
    }
}
