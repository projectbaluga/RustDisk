//! Journal-backed writable access to a raw disk image.
//!
//! Every write is committed to the transaction journal before it is applied to
//! the image. If applying a committed write is interrupted, opening the image
//! again replays the journal before accepting new writes.

use crate::transaction::{
    CommittedTransaction, FileTransactionJournal, TransactionError, TransactionWrite,
    replay_committed_transactions,
};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT_TRANSACTION_ID: AtomicU64 = AtomicU64::new(1);

/// A raw image whose writes are protected by a durable transaction journal.
///
/// The journal is exclusively locked for this handle's lifetime. Calls on this
/// handle are serialized. If a committed write cannot be applied, this handle
/// is poisoned and must be reopened so recovery can replay the committed log.
pub struct JournaledRawImage {
    image_path: PathBuf,
    capacity_bytes: u64,
    journal: FileTransactionJournal,
    recovered_transactions: Vec<CommittedTransaction>,
    operation: Mutex<()>,
    poisoned: Mutex<bool>,
}

impl JournaledRawImage {
    /// Opens an image and journal, replaying all committed writes before return.
    pub fn open(
        image_path: impl AsRef<Path>,
        journal_path: impl AsRef<Path>,
    ) -> Result<Self, TransactionError> {
        Self::open_with_validator(image_path, journal_path, |_, _| Ok(()))
    }

    /// Opens an image after validating every recovered transaction but before
    /// replaying any of them into the backing file.
    pub fn open_with_validator<F>(
        image_path: impl AsRef<Path>,
        journal_path: impl AsRef<Path>,
        validate: F,
    ) -> Result<Self, TransactionError>
    where
        F: FnOnce(u64, &[CommittedTransaction]) -> Result<(), TransactionError>,
    {
        let image_path = image_path.as_ref().to_path_buf();
        let metadata = std::fs::metadata(&image_path).map_err(image_io_error)?;
        if !metadata.is_file() {
            return Err(image_io_error(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "raw image path is not a regular file",
            )));
        }

        let (journal, recovered_transactions) =
            FileTransactionJournal::open_with_image_recovery_and_transactions_validated(
                journal_path,
                &image_path,
                validate,
            )?;
        let recovered_metadata = std::fs::metadata(&image_path).map_err(image_io_error)?;
        if !recovered_metadata.is_file() || recovered_metadata.len() != metadata.len() {
            return Err(image_io_error(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "raw image type or capacity changed during recovery",
            )));
        }

        Ok(Self {
            image_path,
            capacity_bytes: metadata.len(),
            journal,
            recovered_transactions,
            operation: Mutex::new(()),
            poisoned: Mutex::new(false),
        })
    }

    /// Returns the image capacity captured when the handle was opened.
    #[must_use]
    pub const fn capacity_bytes(&self) -> u64 {
        self.capacity_bytes
    }

    /// Returns the committed transactions replayed when this handle was opened.
    ///
    /// This is an initial recovery snapshot; writes made through this handle
    /// after opening are not appended to this slice.
    #[must_use]
    pub fn recovered_transactions(&self) -> &[CommittedTransaction] {
        &self.recovered_transactions
    }

    /// Reads an exact byte range from the writable image.
    pub fn read_bytes(
        &self,
        byte_offset: u64,
        destination: &mut [u8],
    ) -> Result<(), TransactionError> {
        let byte_length =
            u64::try_from(destination.len()).map_err(|_| TransactionError::LengthOverflow)?;
        let end = byte_offset
            .checked_add(byte_length)
            .ok_or(TransactionError::LengthOverflow)?;
        if end > self.capacity_bytes {
            return Err(TransactionError::ImageRangeOutOfBounds {
                byte_offset,
                byte_length,
                capacity_bytes: self.capacity_bytes,
            });
        }
        // Serialize reads with writes so callers never observe an image while
        // a committed transaction is being applied to its backing file.
        let _operation = self
            .operation
            .lock()
            .map_err(|_| TransactionError::Poisoned)?;
        if *self
            .poisoned
            .lock()
            .map_err(|_| TransactionError::Poisoned)?
        {
            return Err(TransactionError::Poisoned);
        }

        let file = std::fs::File::open(&self.image_path).map_err(image_io_error)?;
        crate::read_exact_at(&file, destination, byte_offset).map_err(image_io_error)
    }

    /// Commits and applies one absolute byte-range replacement.
    ///
    /// The complete range is checked before the journal is modified. A success
    /// result means the journal commit and image data sync both completed.
    pub fn write_bytes(&self, byte_offset: u64, payload: &[u8]) -> Result<(), TransactionError> {
        if payload.is_empty() {
            return Err(TransactionError::InvalidRecordShape);
        }
        let byte_length =
            u64::try_from(payload.len()).map_err(|_| TransactionError::LengthOverflow)?;
        let end = byte_offset
            .checked_add(byte_length)
            .ok_or(TransactionError::LengthOverflow)?;
        if end > self.capacity_bytes {
            return Err(TransactionError::ImageRangeOutOfBounds {
                byte_offset,
                byte_length,
                capacity_bytes: self.capacity_bytes,
            });
        }

        let _operation = self
            .operation
            .lock()
            .map_err(|_| TransactionError::Poisoned)?;
        if *self
            .poisoned
            .lock()
            .map_err(|_| TransactionError::Poisoned)?
        {
            return Err(TransactionError::Poisoned);
        }

        let transaction_id = next_transaction_id()?;
        let transaction = crate::transaction::CommittedTransaction {
            transaction_id,
            writes: vec![TransactionWrite {
                byte_offset,
                payload: payload.to_vec(),
            }],
        };

        if let Err(error) = self
            .journal
            .append_transaction(transaction_id, &transaction.writes)
        {
            *self
                .poisoned
                .lock()
                .map_err(|_| TransactionError::Poisoned)? = true;
            return Err(error);
        }

        if let Err(error) =
            replay_committed_transactions(&self.image_path, std::slice::from_ref(&transaction))
        {
            *self
                .poisoned
                .lock()
                .map_err(|_| TransactionError::Poisoned)? = true;
            return Err(error);
        }

        Ok(())
    }
}

fn next_transaction_id() -> Result<u128, TransactionError> {
    let counter = NEXT_TRANSACTION_ID.fetch_add(1, Ordering::Relaxed);
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| TransactionError::LengthOverflow)?
        .as_nanos();
    let process = u128::from(std::process::id());
    let id = (timestamp << 64) ^ (process << 32) ^ u128::from(counter);
    if id == 0 {
        return Err(TransactionError::ZeroTransactionId);
    }
    Ok(id)
}

fn image_io_error(error: std::io::Error) -> TransactionError {
    TransactionError::Io {
        kind: error.kind(),
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::JournaledRawImage;
    use crate::transaction::{TransactionError, scan_transactions};
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    struct TempFiles {
        image: PathBuf,
        journal: PathBuf,
    }

    impl TempFiles {
        fn create() -> Self {
            let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let prefix = format!("rustdisk-writable-{}-{id}", std::process::id());
            let image = std::env::temp_dir().join(format!("{prefix}.img"));
            let journal = std::env::temp_dir().join(format!("{prefix}.journal"));
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&image)
                .expect("create image");
            file.write_all(&[0x5A; 1024]).expect("initialize image");
            Self { image, journal }
        }
    }

    impl Drop for TempFiles {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.image);
            let _ = fs::remove_file(&self.journal);
        }
    }

    #[test]
    fn write_is_journaled_and_applied_to_the_image() {
        let files = TempFiles::create();
        {
            let image = JournaledRawImage::open(&files.image, &files.journal)
                .expect("open journaled image");
            image.write_bytes(128, b"rustdisk").expect("write bytes");
            assert_eq!(image.capacity_bytes(), 1024);
            let contents = fs::read(&files.image).expect("read image");
            assert_eq!(&contents[128..136], b"rustdisk");
        }

        let journal_bytes = fs::read(&files.journal).expect("read journal");
        let scan = scan_transactions(&journal_bytes).expect("scan journal");
        assert_eq!(scan.committed.len(), 1);
        assert_eq!(scan.committed[0].writes[0].byte_offset, 128);

        // Reopening replays the same absolute write and remains idempotent.
        let image = JournaledRawImage::open(&files.image, &files.journal).expect("reopen image");
        let contents = fs::read(&files.image).expect("read recovered image");
        assert_eq!(&contents[128..136], b"rustdisk");
        drop(image);
    }

    #[test]
    fn rejects_out_of_bounds_write_without_changing_image_or_journal() {
        let files = TempFiles::create();
        let original = fs::read(&files.image).expect("read original image");
        let image = JournaledRawImage::open(&files.image, &files.journal).expect("open image");

        assert!(matches!(
            image.write_bytes(1022, b"outside"),
            Err(TransactionError::ImageRangeOutOfBounds { .. })
        ));
        assert_eq!(fs::read(&files.image).expect("read image"), original);
        drop(image);
        assert!(fs::read(&files.journal).expect("read journal").is_empty());
    }

    #[test]
    fn read_returns_the_latest_completed_write() {
        let files = TempFiles::create();
        let image = JournaledRawImage::open(&files.image, &files.journal).expect("open image");
        image.write_bytes(64, b"latest").expect("write bytes");

        let mut actual = [0; 6];
        image.read_bytes(64, &mut actual).expect("read bytes");
        assert_eq!(&actual, b"latest");
    }

    #[test]
    fn rejects_empty_write_without_creating_a_transaction() {
        let files = TempFiles::create();
        let image = JournaledRawImage::open(&files.image, &files.journal).expect("open image");

        assert!(matches!(
            image.write_bytes(0, &[]),
            Err(TransactionError::InvalidRecordShape)
        ));
        drop(image);
        assert!(fs::read(&files.journal).expect("read journal").is_empty());
    }
}
