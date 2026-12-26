//! Transaction-aware write-ahead journal framing and validation.
//!
//! This module implements the transaction protocol, file-backed journal,
//! committed-write replay, and recovery entry point. A successful journal
//! commit is synced before replay; recovery repeats absolute writes safely.

use fs2::FileExt as Fs2FileExt;
use std::collections::HashSet;
use std::error::Error;
use std::fmt;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Mutex;

const MAGIC: &[u8; 8] = b"RUSTTXN1";
const VERSION: u16 = 1;
const HEADER_LENGTH: usize = 52;
const MAX_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;
const MAX_JOURNAL_BYTES: usize = 256 * 1024 * 1024;
const COMMIT_PAYLOAD_LENGTH: usize = 8;

/// Transaction journal record type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum TransactionRecordKind {
    Begin = 1,
    Write = 2,
    Commit = 3,
}

impl TryFrom<u16> for TransactionRecordKind {
    type Error = TransactionError;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::Begin),
            2 => Ok(Self::Write),
            3 => Ok(Self::Commit),
            other => Err(TransactionError::UnknownRecordKind(other)),
        }
    }
}

/// One transaction journal record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransactionRecord {
    pub sequence: u64,
    pub transaction_id: u128,
    pub kind: TransactionRecordKind,
    pub byte_offset: u64,
    pub payload: Vec<u8>,
}

impl TransactionRecord {
    /// Encodes a record with a CRC-32C frame checksum.
    pub fn encode(&self) -> Result<Vec<u8>, TransactionError> {
        validate_record(self)?;
        let payload_length =
            u32::try_from(self.payload.len()).map_err(|_| TransactionError::PayloadTooLarge)?;
        let mut bytes = Vec::with_capacity(HEADER_LENGTH + self.payload.len());
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&VERSION.to_le_bytes());
        bytes.extend_from_slice(&(self.kind as u16).to_le_bytes());
        bytes.extend_from_slice(&self.sequence.to_le_bytes());
        bytes.extend_from_slice(&self.transaction_id.to_le_bytes());
        bytes.extend_from_slice(&self.byte_offset.to_le_bytes());
        bytes.extend_from_slice(&payload_length.to_le_bytes());
        bytes.extend_from_slice(&0_u32.to_le_bytes());
        bytes.extend_from_slice(&self.payload);
        let checksum = crc32c_parts(&bytes[..48], &bytes[HEADER_LENGTH..]);
        bytes[48..52].copy_from_slice(&checksum.to_le_bytes());
        Ok(bytes)
    }
}

/// A complete transaction whose commit marker and write summary validated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommittedTransaction {
    pub transaction_id: u128,
    pub writes: Vec<TransactionWrite>,
}

/// A single image range update belonging to a committed transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransactionWrite {
    pub byte_offset: u64,
    pub payload: Vec<u8>,
}

/// Validated journal state. An open transaction is never eligible for replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransactionScan {
    pub committed: Vec<CommittedTransaction>,
    pub pending_transaction_id: Option<u128>,
    /// Byte offset where the uncommitted transaction begins, if one is open.
    ///
    /// Recovery must discard this transaction as a whole, not merely its
    /// incomplete final record, before appending new transactions.
    pub pending_start_bytes: Option<usize>,
    pub valid_bytes: usize,
    pub last_sequence: u64,
    /// Sequence of the most recent fully committed transaction record.
    pub last_committed_sequence: u64,
    pub incomplete_tail: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransactionError {
    InvalidMagic,
    UnsupportedVersion(u16),
    UnknownRecordKind(u16),
    ZeroSequence,
    SequenceDiscontinuity {
        expected: u64,
        actual: u64,
    },
    ZeroTransactionId,
    InvalidRecordShape,
    PayloadTooLarge,
    JournalTooLarge,
    ChecksumMismatch {
        sequence: u64,
    },
    NestedTransaction,
    MissingTransaction,
    TransactionIdMismatch,
    CommitSummaryMismatch,
    DuplicateTransactionId(u128),
    Poisoned,
    Locked,
    JournalTooLargeAfterAppend,
    ImageRangeOutOfBounds {
        byte_offset: u64,
        byte_length: u64,
        capacity_bytes: u64,
    },
    Io {
        kind: std::io::ErrorKind,
        message: String,
    },
    LengthOverflow,
}

impl fmt::Display for TransactionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "transaction journal validation failed: {self:?}")
    }
}

impl Error for TransactionError {}

/// Scans a transaction journal and returns only transactions with valid commits.
///
/// Records are strictly ordered and transactions cannot interleave. A fully
/// framed but uncommitted transaction at EOF is reported as pending and must
/// not be replayed. An incomplete final record is reported separately.
/// Complete-record corruption is always an error, never treated as a torn tail.
pub fn scan_transactions(bytes: &[u8]) -> Result<TransactionScan, TransactionError> {
    if bytes.len() > MAX_JOURNAL_BYTES {
        return Err(TransactionError::JournalTooLarge);
    }

    let mut cursor = 0_usize;
    let mut expected_sequence = 1_u64;
    let mut committed = Vec::new();
    let mut pending: Option<(u128, Vec<TransactionWrite>, Vec<u8>)> = None;
    let mut pending_start_bytes = None;
    let mut incomplete_tail = false;
    let mut transaction_ids = HashSet::new();
    let mut last_committed_sequence = 0_u64;

    while cursor < bytes.len() {
        let remaining = bytes.len() - cursor;
        if remaining < HEADER_LENGTH {
            incomplete_tail = true;
            break;
        }

        let header = &bytes[cursor..cursor + HEADER_LENGTH];
        if &header[..8] != MAGIC {
            return Err(TransactionError::InvalidMagic);
        }
        let version = read_u16(&header[8..10]);
        if version != VERSION {
            return Err(TransactionError::UnsupportedVersion(version));
        }
        let kind = TransactionRecordKind::try_from(read_u16(&header[10..12]))?;
        let sequence = read_u64(&header[12..20]);
        if sequence == 0 {
            return Err(TransactionError::ZeroSequence);
        }
        if sequence != expected_sequence {
            return Err(TransactionError::SequenceDiscontinuity {
                expected: expected_sequence,
                actual: sequence,
            });
        }
        let transaction_id = read_u128(&header[20..36]);
        if transaction_id == 0 {
            return Err(TransactionError::ZeroTransactionId);
        }
        let byte_offset = read_u64(&header[36..44]);
        let payload_length = read_u32(&header[44..48]) as usize;
        if payload_length > MAX_PAYLOAD_BYTES {
            return Err(TransactionError::PayloadTooLarge);
        }
        let total_length = HEADER_LENGTH
            .checked_add(payload_length)
            .ok_or(TransactionError::LengthOverflow)?;
        if remaining < total_length {
            incomplete_tail = true;
            break;
        }
        let payload = &bytes[cursor + HEADER_LENGTH..cursor + total_length];
        let checksum = read_u32(&header[48..52]);
        if checksum != crc32c_parts(&header[..48], payload) {
            return Err(TransactionError::ChecksumMismatch { sequence });
        }

        match kind {
            TransactionRecordKind::Begin => {
                if !payload.is_empty() || byte_offset != 0 || pending.is_some() {
                    return Err(TransactionError::NestedTransaction);
                }
                if !transaction_ids.insert(transaction_id) {
                    return Err(TransactionError::DuplicateTransactionId(transaction_id));
                }
                pending = Some((transaction_id, Vec::new(), Vec::new()));
                pending_start_bytes = Some(cursor);
            }
            TransactionRecordKind::Write => {
                if payload.is_empty() {
                    return Err(TransactionError::InvalidRecordShape);
                }
                let Some((active_id, writes, digest_input)) = pending.as_mut() else {
                    return Err(TransactionError::MissingTransaction);
                };
                if *active_id != transaction_id {
                    return Err(TransactionError::TransactionIdMismatch);
                }
                let payload_len =
                    u32::try_from(payload.len()).map_err(|_| TransactionError::PayloadTooLarge)?;
                digest_input.extend_from_slice(&byte_offset.to_le_bytes());
                digest_input.extend_from_slice(&payload_len.to_le_bytes());
                digest_input.extend_from_slice(payload);
                writes.push(TransactionWrite {
                    byte_offset,
                    payload: payload.to_vec(),
                });
            }
            TransactionRecordKind::Commit => {
                if byte_offset != 0 || payload.len() != COMMIT_PAYLOAD_LENGTH {
                    return Err(TransactionError::InvalidRecordShape);
                }
                let Some((active_id, writes, digest_input)) = pending.take() else {
                    return Err(TransactionError::MissingTransaction);
                };
                if active_id != transaction_id {
                    return Err(TransactionError::TransactionIdMismatch);
                }
                let write_count = read_u32(&payload[..4]);
                let digest = read_u32(&payload[4..8]);
                if usize::try_from(write_count).ok() != Some(writes.len())
                    || digest != crc32c(&digest_input)
                {
                    return Err(TransactionError::CommitSummaryMismatch);
                }
                committed.push(CommittedTransaction {
                    transaction_id,
                    writes,
                });
                pending_start_bytes = None;
                last_committed_sequence = sequence;
            }
        }

        cursor += total_length;
        expected_sequence = expected_sequence
            .checked_add(1)
            .ok_or(TransactionError::LengthOverflow)?;
    }

    Ok(TransactionScan {
        committed,
        pending_transaction_id: pending.map(|(id, _, _)| id),
        pending_start_bytes,
        valid_bytes: cursor,
        last_sequence: expected_sequence - 1,
        last_committed_sequence,
        incomplete_tail,
    })
}

/// File-backed transaction journal.
///
/// The writer serializes callers within this process and holds an operating-
/// system exclusive file lock for the lifetime of the handle. A failed write
/// or sync poisons this handle.
/// Reopen it to determine whether the last transaction committed.
pub struct FileTransactionJournal {
    state: Mutex<FileTransactionJournalState>,
}

struct FileTransactionJournalState {
    file: std::fs::File,
    next_sequence: u64,
    transaction_ids: HashSet<u128>,
    poisoned: bool,
}

impl Drop for FileTransactionJournal {
    fn drop(&mut self) {
        let state = self
            .state
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = Fs2FileExt::unlock(&state.file);
    }
}

impl FileTransactionJournal {
    /// Opens a journal, validates it, and removes any uncommitted final
    /// transaction before returning the committed transactions for recovery.
    /// An exclusive operating-system lock is held until the journal is dropped.
    ///
    /// Complete-record corruption is rejected. A torn final record outside a
    /// transaction is truncated to the last valid boundary. If a transaction
    /// is pending, the entire transaction is truncated from its Begin record.
    pub fn open(
        path: impl AsRef<Path>,
    ) -> Result<(Self, Vec<CommittedTransaction>), TransactionError> {
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .map_err(transaction_io_error)?;
        file.try_lock_exclusive().map_err(|error| {
            let lock_contended = error.kind() == std::io::ErrorKind::WouldBlock || {
                #[cfg(windows)]
                {
                    // LockFileEx reports ERROR_LOCK_VIOLATION (33) when
                    // another process owns the requested byte range.
                    error.raw_os_error() == Some(33)
                }
                #[cfg(not(windows))]
                {
                    false
                }
            };
            if lock_contended {
                TransactionError::Locked
            } else {
                transaction_io_error(error)
            }
        })?;
        let length = file.metadata().map_err(transaction_io_error)?.len();
        let length = usize::try_from(length).map_err(|_| TransactionError::JournalTooLarge)?;
        if length > MAX_JOURNAL_BYTES {
            return Err(TransactionError::JournalTooLarge);
        }

        let mut bytes = Vec::with_capacity(length);
        file.read_to_end(&mut bytes).map_err(transaction_io_error)?;
        let scan = scan_transactions(&bytes)?;

        let truncate_to = scan.pending_start_bytes.unwrap_or(scan.valid_bytes);
        if scan.pending_start_bytes.is_some() || scan.incomplete_tail {
            file.set_len(truncate_to as u64)
                .map_err(transaction_io_error)?;
            file.sync_data().map_err(transaction_io_error)?;
        }

        let next_sequence = scan
            .last_committed_sequence
            .checked_add(1)
            .ok_or(TransactionError::LengthOverflow)?;
        let transaction_ids = scan
            .committed
            .iter()
            .map(|transaction| transaction.transaction_id)
            .collect();

        file.seek(SeekFrom::End(0)).map_err(transaction_io_error)?;
        Ok((
            Self {
                state: Mutex::new(FileTransactionJournalState {
                    file,
                    next_sequence,
                    transaction_ids,
                    poisoned: false,
                }),
            },
            scan.committed,
        ))
    }

    /// Opens the journal, recovers its committed transactions into the image,
    /// and returns the locked journal for subsequent appends.
    ///
    /// Recovery is replayed from the beginning on every open. Because each
    /// transaction consists of absolute byte-range replacements, this is safe
    /// to repeat after interruption. The journal is retained unchanged.
    pub fn open_with_image_recovery(
        journal_path: impl AsRef<Path>,
        image_path: impl AsRef<Path>,
    ) -> Result<Self, TransactionError> {
        Self::open_with_image_recovery_and_transactions(journal_path, image_path)
            .map(|(journal, _)| journal)
    }

    /// Opens and recovers an image, also returning the committed transactions
    /// that were replayed. The journal remains exclusively locked by the
    /// returned handle.
    pub fn open_with_image_recovery_and_transactions(
        journal_path: impl AsRef<Path>,
        image_path: impl AsRef<Path>,
    ) -> Result<(Self, Vec<CommittedTransaction>), TransactionError> {
        Self::open_with_image_recovery_and_transactions_validated(
            journal_path,
            image_path,
            |_, _| Ok(()),
        )
    }

    /// Validates the complete recovery set before applying any committed write.
    ///
    /// The journal remains locked while validation and replay are performed.
    /// A validator error leaves the backing image untouched.
    pub fn open_with_image_recovery_and_transactions_validated<F>(
        journal_path: impl AsRef<Path>,
        image_path: impl AsRef<Path>,
        validate: F,
    ) -> Result<(Self, Vec<CommittedTransaction>), TransactionError>
    where
        F: FnOnce(u64, &[CommittedTransaction]) -> Result<(), TransactionError>,
    {
        let (journal, committed) = Self::open(journal_path)?;
        let capacity_bytes = std::fs::metadata(image_path.as_ref())
            .map_err(transaction_io_error)?
            .len();
        validate(capacity_bytes, &committed)?;
        replay_committed_transactions(image_path, &committed)?;
        Ok((journal, committed))
    }

    /// Appends a complete transaction using separate data and commit barriers.
    ///
    /// Begin and Write frames are written and synced first. The Commit frame is
    /// then written and synced. Success is reported only after the second sync
    /// returns successfully. A sync error leaves the commit outcome uncertain;
    /// the poisoned handle must be closed and reopened to inspect the journal.
    pub fn append_transaction(
        &self,
        transaction_id: u128,
        writes: &[TransactionWrite],
    ) -> Result<(), TransactionError> {
        if transaction_id == 0 {
            return Err(TransactionError::ZeroTransactionId);
        }
        if writes.is_empty() {
            return Err(TransactionError::InvalidRecordShape);
        }

        let mut digest_input = Vec::new();
        for write in writes {
            if write.payload.is_empty() {
                return Err(TransactionError::InvalidRecordShape);
            }
            if write.payload.len() > MAX_PAYLOAD_BYTES {
                return Err(TransactionError::PayloadTooLarge);
            }
            let payload_length = u32::try_from(write.payload.len())
                .map_err(|_| TransactionError::PayloadTooLarge)?;
            digest_input.extend_from_slice(&write.byte_offset.to_le_bytes());
            digest_input.extend_from_slice(&payload_length.to_le_bytes());
            digest_input.extend_from_slice(&write.payload);
        }
        let write_count =
            u32::try_from(writes.len()).map_err(|_| TransactionError::LengthOverflow)?;

        let mut state = self.state.lock().map_err(|_| TransactionError::Poisoned)?;
        if state.poisoned {
            return Err(TransactionError::Poisoned);
        }
        if state.transaction_ids.contains(&transaction_id) {
            return Err(TransactionError::DuplicateTransactionId(transaction_id));
        }

        let begin_sequence = state.next_sequence;
        let after_writes = begin_sequence
            .checked_add(1)
            .and_then(|value| value.checked_add(u64::try_from(writes.len()).ok()?))
            .ok_or(TransactionError::LengthOverflow)?;
        let commit_sequence = after_writes;
        let following_sequence = commit_sequence
            .checked_add(1)
            .ok_or(TransactionError::LengthOverflow)?;

        let begin = TransactionRecord {
            sequence: begin_sequence,
            transaction_id,
            kind: TransactionRecordKind::Begin,
            byte_offset: 0,
            payload: Vec::new(),
        };
        let mut data_frames = begin.encode()?;
        for (index, write) in writes.iter().enumerate() {
            let sequence = begin_sequence
                .checked_add(1)
                .and_then(|value| value.checked_add(u64::try_from(index).ok()?))
                .ok_or(TransactionError::LengthOverflow)?;
            let record = TransactionRecord {
                sequence,
                transaction_id,
                kind: TransactionRecordKind::Write,
                byte_offset: write.byte_offset,
                payload: write.payload.clone(),
            };
            data_frames.extend_from_slice(&record.encode()?);
        }

        let mut commit_payload = Vec::with_capacity(COMMIT_PAYLOAD_LENGTH);
        commit_payload.extend_from_slice(&write_count.to_le_bytes());
        commit_payload.extend_from_slice(&crc32c(&digest_input).to_le_bytes());
        let commit = TransactionRecord {
            sequence: commit_sequence,
            transaction_id,
            kind: TransactionRecordKind::Commit,
            byte_offset: 0,
            payload: commit_payload,
        };
        let commit_frame = commit.encode()?;

        let current_length = state.file.metadata().map_err(transaction_io_error)?.len();
        let appended_length = u64::try_from(data_frames.len())
            .ok()
            .and_then(|value| value.checked_add(u64::try_from(commit_frame.len()).ok()?))
            .ok_or(TransactionError::LengthOverflow)?;
        let new_length = current_length
            .checked_add(appended_length)
            .ok_or(TransactionError::LengthOverflow)?;
        if new_length > MAX_JOURNAL_BYTES as u64 {
            return Err(TransactionError::JournalTooLargeAfterAppend);
        }

        let result = (|| {
            state
                .file
                .seek(SeekFrom::End(0))
                .map_err(transaction_io_error)?;
            state
                .file
                .write_all(&data_frames)
                .map_err(transaction_io_error)?;
            state.file.sync_data().map_err(transaction_io_error)?;
            state
                .file
                .write_all(&commit_frame)
                .map_err(transaction_io_error)?;
            state.file.sync_data().map_err(transaction_io_error)?;
            Ok::<(), TransactionError>(())
        })();

        if let Err(error) = result {
            state.poisoned = true;
            return Err(error);
        }

        state.next_sequence = following_sequence;
        state.transaction_ids.insert(transaction_id);
        Ok(())
    }
}

/// Replays committed transactions into a raw image in journal order.
///
/// Each transaction is written using positional I/O and followed by a data
/// sync. Replaying the same committed list again is safe: writes are absolute
/// byte-range replacements, so recovery can restart from the first transaction
/// after an interrupted replay. The image is exclusively locked for the whole
/// operation. This function does not retire or checkpoint the journal.
pub fn replay_committed_transactions(
    image_path: impl AsRef<Path>,
    transactions: &[CommittedTransaction],
) -> Result<(), TransactionError> {
    let image = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(image_path)
        .map_err(transaction_io_error)?;

    image.try_lock_exclusive().map_err(|error| {
        let lock_contended = error.kind() == std::io::ErrorKind::WouldBlock || {
            #[cfg(windows)]
            {
                error.raw_os_error() == Some(33)
            }
            #[cfg(not(windows))]
            {
                false
            }
        };
        if lock_contended {
            TransactionError::Locked
        } else {
            transaction_io_error(error)
        }
    })?;

    let capacity_bytes = image.metadata().map_err(transaction_io_error)?.len();

    // Validate every range before mutating the image. This prevents a malformed
    // later transaction from leaving an otherwise valid prefix partially applied.
    for transaction in transactions {
        for write in &transaction.writes {
            if write.payload.is_empty() {
                return Err(TransactionError::InvalidRecordShape);
            }
            let byte_length =
                u64::try_from(write.payload.len()).map_err(|_| TransactionError::LengthOverflow)?;
            let end = write
                .byte_offset
                .checked_add(byte_length)
                .ok_or(TransactionError::LengthOverflow)?;
            if end > capacity_bytes {
                return Err(TransactionError::ImageRangeOutOfBounds {
                    byte_offset: write.byte_offset,
                    byte_length,
                    capacity_bytes,
                });
            }
        }
    }

    for transaction in transactions {
        for write in &transaction.writes {
            write_all_at(&image, &write.payload, write.byte_offset)
                .map_err(transaction_io_error)?;
        }
        image.sync_data().map_err(transaction_io_error)?;
    }

    Ok(())
}

#[cfg(unix)]
fn write_at(file: &std::fs::File, buffer: &[u8], offset: u64) -> std::io::Result<usize> {
    use std::os::unix::fs::FileExt;
    file.write_at(buffer, offset)
}

#[cfg(windows)]
fn write_at(file: &std::fs::File, buffer: &[u8], offset: u64) -> std::io::Result<usize> {
    use std::os::windows::fs::FileExt;
    file.seek_write(buffer, offset)
}

fn write_all_at(file: &std::fs::File, mut buffer: &[u8], mut offset: u64) -> std::io::Result<()> {
    while !buffer.is_empty() {
        let written = write_at(file, buffer, offset)?;
        if written == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "raw image write returned zero bytes",
            ));
        }
        let advance = u64::try_from(written).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "write length cannot be represented as a file offset",
            )
        })?;
        offset = offset.checked_add(advance).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "file offset overflowed")
        })?;
        buffer = &buffer[written..];
    }
    Ok(())
}

fn transaction_io_error(error: std::io::Error) -> TransactionError {
    TransactionError::Io {
        kind: error.kind(),
        message: error.to_string(),
    }
}

fn validate_record(record: &TransactionRecord) -> Result<(), TransactionError> {
    if record.sequence == 0 {
        return Err(TransactionError::ZeroSequence);
    }
    if record.transaction_id == 0 {
        return Err(TransactionError::ZeroTransactionId);
    }
    if record.payload.len() > MAX_PAYLOAD_BYTES {
        return Err(TransactionError::PayloadTooLarge);
    }
    let valid = match record.kind {
        TransactionRecordKind::Begin => record.payload.is_empty() && record.byte_offset == 0,
        TransactionRecordKind::Write => !record.payload.is_empty(),
        TransactionRecordKind::Commit => {
            record.payload.len() == COMMIT_PAYLOAD_LENGTH && record.byte_offset == 0
        }
    };
    if !valid {
        return Err(TransactionError::InvalidRecordShape);
    }
    Ok(())
}

fn read_u16(bytes: &[u8]) -> u16 {
    u16::from_le_bytes([bytes[0], bytes[1]])
}
fn read_u32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}
fn read_u64(bytes: &[u8]) -> u64 {
    u64::from_le_bytes(bytes.try_into().expect("fixed-width slice"))
}
fn read_u128(bytes: &[u8]) -> u128 {
    u128::from_le_bytes(bytes.try_into().expect("fixed-width slice"))
}
fn crc32c_parts(first: &[u8], second: &[u8]) -> u32 {
    let mut crc = !0_u32;
    for byte in first.iter().chain(second) {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0x82F6_3B78 & (0_u32.wrapping_sub(crc & 1)));
        }
    }
    !crc
}
fn crc32c(bytes: &[u8]) -> u32 {
    crc32c_parts(bytes, &[])
}

#[cfg(test)]
mod tests {
    use super::{TransactionError, TransactionRecord, TransactionRecordKind, scan_transactions};

    fn record(sequence: u64, kind: TransactionRecordKind, payload: Vec<u8>) -> TransactionRecord {
        TransactionRecord {
            sequence,
            transaction_id: 42,
            kind,
            byte_offset: if kind == TransactionRecordKind::Write {
                4096
            } else {
                0
            },
            payload,
        }
    }

    fn committed_bytes() -> Vec<u8> {
        let write = b"block contents".to_vec();
        let mut digest_input = Vec::new();
        digest_input.extend_from_slice(&4096_u64.to_le_bytes());
        digest_input.extend_from_slice(&(write.len() as u32).to_le_bytes());
        digest_input.extend_from_slice(&write);
        let digest = super::crc32c(&digest_input);
        let mut commit_payload = Vec::new();
        commit_payload.extend_from_slice(&1_u32.to_le_bytes());
        commit_payload.extend_from_slice(&digest.to_le_bytes());

        let records = [
            record(1, TransactionRecordKind::Begin, Vec::new()),
            record(2, TransactionRecordKind::Write, write),
            record(3, TransactionRecordKind::Commit, commit_payload),
        ];
        records
            .iter()
            .flat_map(|entry| entry.encode().expect("encode record"))
            .collect()
    }

    #[test]
    fn exposes_only_fully_committed_transactions() {
        let scan = scan_transactions(&committed_bytes()).expect("scan committed transaction");
        assert_eq!(scan.committed.len(), 1);
        assert_eq!(scan.committed[0].transaction_id, 42);
        assert_eq!(scan.committed[0].writes.len(), 1);
        assert_eq!(scan.committed[0].writes[0].byte_offset, 4096);
        assert_eq!(scan.pending_transaction_id, None);
        assert!(!scan.incomplete_tail);
    }

    #[test]
    fn leaves_uncommitted_transaction_pending_and_not_replayable() {
        let mut bytes = record(1, TransactionRecordKind::Begin, Vec::new())
            .encode()
            .expect("encode begin");
        bytes.extend_from_slice(
            &record(2, TransactionRecordKind::Write, b"pending".to_vec())
                .encode()
                .expect("encode write"),
        );
        let scan = scan_transactions(&bytes).expect("scan pending transaction");
        assert!(scan.committed.is_empty());
        assert_eq!(scan.pending_transaction_id, Some(42));
        assert_eq!(scan.pending_start_bytes, Some(0));
        assert!(!scan.incomplete_tail);
    }

    #[test]
    fn rejects_commit_with_wrong_write_summary() {
        let mut bytes = committed_bytes();
        let last = bytes.len() - 8;
        bytes[last..last + 4].copy_from_slice(&9_u32.to_le_bytes());
        let checksum = super::crc32c_parts(
            &bytes[bytes.len() - 8 - 52..bytes.len() - 8 - 4],
            &bytes[bytes.len() - 8..],
        );
        let checksum_offset = bytes.len() - 8 - 4;
        bytes[checksum_offset..checksum_offset + 4].copy_from_slice(&checksum.to_le_bytes());
        assert!(matches!(
            scan_transactions(&bytes),
            Err(TransactionError::CommitSummaryMismatch)
        ));
    }

    #[test]
    fn reports_incomplete_final_record_without_committing_pending_work() {
        let mut bytes = record(1, TransactionRecordKind::Begin, Vec::new())
            .encode()
            .expect("encode begin");
        let write = record(2, TransactionRecordKind::Write, b"partial".to_vec())
            .encode()
            .expect("encode write");
        bytes.extend_from_slice(&write[..20]);
        let scan = scan_transactions(&bytes).expect("scan torn tail");
        assert_eq!(scan.pending_transaction_id, Some(42));
        assert_eq!(scan.pending_start_bytes, Some(0));
        assert!(scan.incomplete_tail);
    }

    #[test]
    fn replay_applies_committed_writes_and_is_idempotent() {
        use super::{CommittedTransaction, TransactionWrite, replay_committed_transactions};
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rustdisk-replay-image-{}-{id}.img",
            std::process::id()
        ));
        std::fs::write(&path, vec![0_u8; 8192]).expect("create image");

        let transactions = vec![
            CommittedTransaction {
                transaction_id: 1,
                writes: vec![TransactionWrite {
                    byte_offset: 512,
                    payload: b"first".to_vec(),
                }],
            },
            CommittedTransaction {
                transaction_id: 2,
                writes: vec![TransactionWrite {
                    byte_offset: 512,
                    payload: b"later".to_vec(),
                }],
            },
        ];

        replay_committed_transactions(&path, &transactions).expect("first replay");
        let once = std::fs::read(&path).expect("read image after replay");
        assert_eq!(&once[512..517], b"later");

        replay_committed_transactions(&path, &transactions).expect("repeat replay");
        let twice = std::fs::read(&path).expect("read image after repeat replay");
        assert_eq!(twice, once);

        std::fs::remove_file(path).expect("remove image");
    }

    #[test]
    fn replay_prevalidates_all_ranges_before_mutating_the_image() {
        use super::{CommittedTransaction, TransactionWrite, replay_committed_transactions};
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rustdisk-replay-prevalidate-{}-{id}.img",
            std::process::id()
        ));
        let original = vec![0x5A_u8; 1024];
        std::fs::write(&path, &original).expect("create image");

        let transactions = vec![
            CommittedTransaction {
                transaction_id: 1,
                writes: vec![TransactionWrite {
                    byte_offset: 128,
                    payload: b"valid".to_vec(),
                }],
            },
            CommittedTransaction {
                transaction_id: 2,
                writes: vec![TransactionWrite {
                    byte_offset: 1022,
                    payload: b"outside".to_vec(),
                }],
            },
        ];

        assert!(matches!(
            replay_committed_transactions(&path, &transactions),
            Err(TransactionError::ImageRangeOutOfBounds { .. })
        ));
        assert_eq!(
            std::fs::read(&path).expect("read unchanged image"),
            original
        );

        std::fs::remove_file(path).expect("remove image");
    }

    #[test]
    fn opening_with_recovery_replays_journal_before_returning() {
        use super::{FileTransactionJournal, TransactionWrite};
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let stem = format!("rustdisk-open-recovery-{}-{id}", std::process::id());
        let journal_path = std::env::temp_dir().join(format!("{stem}.log"));
        let image_path = std::env::temp_dir().join(format!("{stem}.img"));
        std::fs::write(&image_path, vec![0_u8; 4096]).expect("create image");

        {
            let (journal, _) = FileTransactionJournal::open(&journal_path).expect("open journal");
            journal
                .append_transaction(
                    501,
                    &[TransactionWrite {
                        byte_offset: 1024,
                        payload: b"recovered".to_vec(),
                    }],
                )
                .expect("commit image write");
        }

        let journal = FileTransactionJournal::open_with_image_recovery(&journal_path, &image_path)
            .expect("open and replay image");
        assert_eq!(
            &std::fs::read(&image_path).expect("read recovered image")[1024..1033],
            b"recovered"
        );
        drop(journal);

        std::fs::remove_file(journal_path).expect("remove journal");
        std::fs::remove_file(image_path).expect("remove image");
    }

    #[test]
    fn replay_rejects_out_of_bounds_before_mutating_image() {
        use super::{CommittedTransaction, TransactionWrite, replay_committed_transactions};
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rustdisk-replay-bounds-{}-{id}.img",
            std::process::id()
        ));
        let original = vec![0xA5_u8; 1024];
        std::fs::write(&path, &original).expect("create image");
        let transactions = vec![CommittedTransaction {
            transaction_id: 3,
            writes: vec![TransactionWrite {
                byte_offset: 1020,
                payload: b"too long".to_vec(),
            }],
        }];

        assert!(matches!(
            replay_committed_transactions(&path, &transactions),
            Err(super::TransactionError::ImageRangeOutOfBounds { .. })
        ));
        assert_eq!(
            std::fs::read(&path).expect("read unchanged image"),
            original
        );
        std::fs::remove_file(path).expect("remove image");
    }

    #[test]
    fn file_transaction_journal_rejects_a_second_process_owner() {
        use super::FileTransactionJournal;
        use std::process::Command;
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rustdisk-transaction-lock-{}-{id}.log",
            std::process::id()
        ));
        {
            let (_first, recovered) =
                FileTransactionJournal::open(&path).expect("open first journal owner");
            assert!(recovered.is_empty());

            let output = Command::new(std::env::current_exe().expect("test executable path"))
                .arg("--exact")
                .arg("transaction::tests::file_transaction_journal_child_observes_exclusive_lock")
                .arg("--nocapture")
                .env("RUSTDISK_TEST_LOCK_PATH", &path)
                .output()
                .expect("run lock contender in a separate process");
            assert!(
                output.status.success(),
                "child process failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let (_after_release, recovered) =
            FileTransactionJournal::open(&path).expect("lock released after drop");
        assert!(recovered.is_empty());
        drop(_after_release);
        std::fs::remove_file(path).expect("remove journal");
    }

    #[test]
    fn file_transaction_journal_child_observes_exclusive_lock() {
        use super::{FileTransactionJournal, TransactionError};
        let Ok(path) = std::env::var("RUSTDISK_TEST_LOCK_PATH") else {
            return;
        };
        assert!(matches!(
            FileTransactionJournal::open(path),
            Err(TransactionError::Locked)
        ));
    }

    #[test]
    fn file_transaction_journal_commits_and_recovers_transactions() {
        use super::{FileTransactionJournal, TransactionWrite};
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock after Unix epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "rustdisk-transaction-journal-{}-{timestamp}-{id}.log",
            std::process::id()
        ));
        let writes = vec![
            TransactionWrite {
                byte_offset: 4096,
                payload: b"first".to_vec(),
            },
            TransactionWrite {
                byte_offset: 8192,
                payload: b"second".to_vec(),
            },
        ];
        {
            let (journal, recovered) = FileTransactionJournal::open(&path).expect("open journal");
            assert!(recovered.is_empty());
            journal
                .append_transaction(1001, &writes)
                .expect("commit transaction");
            drop(journal);
            drop(recovered);
        }
        {
            let (journal, recovered) = FileTransactionJournal::open(&path).expect("reopen journal");
            assert_eq!(recovered.len(), 1);
            assert_eq!(recovered[0].transaction_id, 1001);
            assert_eq!(recovered[0].writes, writes);
            assert!(matches!(
                journal.append_transaction(1001, &recovered[0].writes),
                Err(super::TransactionError::DuplicateTransactionId(1001))
            ));
            drop(journal);
            drop(recovered);
        }
        std::fs::remove_file(path).expect("remove journal");
    }

    #[test]
    fn file_transaction_journal_discards_entire_pending_transaction_on_open() {
        use super::{FileTransactionJournal, TransactionWrite};
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rustdisk-transaction-pending-{}-{id}.log",
            std::process::id()
        ));
        let committed = committed_bytes();
        let begin = TransactionRecord {
            sequence: 4,
            transaction_id: 77,
            kind: TransactionRecordKind::Begin,
            byte_offset: 0,
            payload: Vec::new(),
        }
        .encode()
        .expect("encode begin");
        let pending_write = TransactionRecord {
            sequence: 5,
            transaction_id: 77,
            kind: TransactionRecordKind::Write,
            byte_offset: 12288,
            payload: b"uncommitted".to_vec(),
        }
        .encode()
        .expect("encode pending write");
        let mut bytes = committed;
        bytes.extend_from_slice(&begin);
        bytes.extend_from_slice(&pending_write);
        std::fs::write(&path, &bytes).expect("write pending journal");
        {
            let (journal, recovered) =
                FileTransactionJournal::open(&path).expect("recover journal");
            assert_eq!(recovered.len(), 1);
            assert_eq!(recovered[0].transaction_id, 42);
            journal
                .append_transaction(
                    1002,
                    &[TransactionWrite {
                        byte_offset: 16384,
                        payload: b"after recovery".to_vec(),
                    }],
                )
                .expect("append after recovery");
        }
        let recovered_bytes = std::fs::read(&path).expect("read recovered journal");
        let scan = scan_transactions(&recovered_bytes).expect("scan recovered journal");
        assert_eq!(scan.last_sequence, 6);
        assert_eq!(scan.last_committed_sequence, 6);
        assert_eq!(scan.pending_transaction_id, None);
        assert_eq!(scan.committed.len(), 2);
        assert_eq!(scan.committed[1].transaction_id, 1002);
        std::fs::remove_file(path).expect("remove journal");
    }
}
