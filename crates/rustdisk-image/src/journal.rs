//! Versioned write-ahead journal record framing and recovery scanning.
//!
//! This module is deliberately an in-memory format layer. It does not claim
//! durable file writes, atomic append, flush ordering, or crash recovery of an
//! image. Those guarantees require a platform-specific I/O layer and fault tests.

use std::error::Error;
use std::fmt;

const MAGIC: &[u8; 8] = b"RUSTJNL1";
const VERSION: u16 = 1;
const RECORD_KIND_WRITE: u16 = 1;
const HEADER_LENGTH: usize = 36;
const MAX_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;
const MAX_JOURNAL_BYTES: u64 = 256 * 1024 * 1024;

/// A decoded write-intent record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalRecord {
    /// Monotonically increasing transaction sequence, starting at one.
    pub sequence: u64,
    /// Byte offset in the target image.
    pub byte_offset: u64,
    /// Replacement bytes for the specified image range.
    pub payload: Vec<u8>,
}

/// Why scanning stopped after the last complete valid record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JournalTail {
    /// The input ended exactly at a record boundary.
    Clean,
    /// The final header or payload is incomplete and may be a torn append.
    IncompleteRecord,
}

/// Valid records and the byte boundary through which the journal is trusted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalScan {
    pub records: Vec<JournalRecord>,
    pub valid_bytes: usize,
    pub tail: JournalTail,
}

/// Invalid journal encoding or integrity failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JournalError {
    InvalidMagic,
    UnsupportedVersion(u16),
    UnsupportedRecordKind(u16),
    ZeroSequence,
    SequenceDiscontinuity {
        expected: u64,
        actual: u64,
    },
    EmptyPayload,
    PayloadTooLarge,
    ChecksumMismatch {
        sequence: u64,
    },
    LengthOverflow,
    JournalTooLarge,
    Poisoned,
    Io {
        kind: std::io::ErrorKind,
        message: String,
    },
}

impl fmt::Display for JournalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidMagic => write!(f, "invalid journal magic"),
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported journal version {version}")
            }
            Self::UnsupportedRecordKind(kind) => {
                write!(f, "unsupported journal record kind {kind}")
            }
            Self::ZeroSequence => write!(f, "journal sequence must be nonzero"),
            Self::SequenceDiscontinuity { expected, actual } => {
                write!(
                    f,
                    "journal sequence discontinuity: expected {expected}, got {actual}"
                )
            }
            Self::EmptyPayload => write!(f, "write journal payload must not be empty"),
            Self::PayloadTooLarge => write!(f, "journal payload exceeds the format limit"),
            Self::ChecksumMismatch { sequence } => {
                write!(f, "journal checksum mismatch at sequence {sequence}")
            }
            Self::LengthOverflow => write!(f, "journal record length overflow"),
            Self::JournalTooLarge => write!(f, "journal exceeds the configured 256 MiB limit"),
            Self::Poisoned => write!(
                f,
                "journal is poisoned after an uncertain I/O failure; reopen for recovery"
            ),
            Self::Io { message, .. } => write!(f, "journal I/O failed: {message}"),
        }
    }
}

impl Error for JournalError {}

impl JournalRecord {
    /// Encodes one version-1 write record with a CRC-32C integrity checksum.
    pub fn encode(&self) -> Result<Vec<u8>, JournalError> {
        if self.sequence == 0 {
            return Err(JournalError::ZeroSequence);
        }
        if self.payload.is_empty() {
            return Err(JournalError::EmptyPayload);
        }
        if self.payload.len() > MAX_PAYLOAD_BYTES {
            return Err(JournalError::PayloadTooLarge);
        }
        let payload_length =
            u32::try_from(self.payload.len()).map_err(|_| JournalError::PayloadTooLarge)?;
        let total_length = HEADER_LENGTH
            .checked_add(self.payload.len())
            .ok_or(JournalError::LengthOverflow)?;

        let mut encoded = Vec::with_capacity(total_length);
        encoded.extend_from_slice(MAGIC);
        encoded.extend_from_slice(&VERSION.to_le_bytes());
        encoded.extend_from_slice(&RECORD_KIND_WRITE.to_le_bytes());
        encoded.extend_from_slice(&self.sequence.to_le_bytes());
        encoded.extend_from_slice(&self.byte_offset.to_le_bytes());
        encoded.extend_from_slice(&payload_length.to_le_bytes());
        encoded.extend_from_slice(&0_u32.to_le_bytes());
        encoded.extend_from_slice(&self.payload);

        let checksum = crc32c_parts(&encoded[..32], &encoded[HEADER_LENGTH..]);
        encoded[32..36].copy_from_slice(&checksum.to_le_bytes());
        Ok(encoded)
    }
}

/// Scans complete records and identifies an incomplete trailing append.
///
/// A malformed complete record is an error, not a recoverable tail. The
/// caller must not truncate or replay anything until a separate durability
/// policy has decided how to handle the reported result.
pub fn scan_journal(bytes: &[u8]) -> Result<JournalScan, JournalError> {
    let mut records = Vec::new();
    let mut cursor = 0_usize;
    let mut expected_sequence = 1_u64;

    while cursor < bytes.len() {
        let remaining = bytes.len() - cursor;
        if remaining < HEADER_LENGTH {
            return Ok(JournalScan {
                records,
                valid_bytes: cursor,
                tail: JournalTail::IncompleteRecord,
            });
        }

        let header = &bytes[cursor..cursor + HEADER_LENGTH];
        if &header[..8] != MAGIC {
            return Err(JournalError::InvalidMagic);
        }
        let version = read_u16(&header[8..10]);
        if version != VERSION {
            return Err(JournalError::UnsupportedVersion(version));
        }
        let kind = read_u16(&header[10..12]);
        if kind != RECORD_KIND_WRITE {
            return Err(JournalError::UnsupportedRecordKind(kind));
        }

        let sequence = read_u64(&header[12..20]);
        if sequence == 0 {
            return Err(JournalError::ZeroSequence);
        }
        if sequence != expected_sequence {
            return Err(JournalError::SequenceDiscontinuity {
                expected: expected_sequence,
                actual: sequence,
            });
        }

        let byte_offset = read_u64(&header[20..28]);
        let payload_length = read_u32(&header[28..32]) as usize;
        if payload_length == 0 {
            return Err(JournalError::EmptyPayload);
        }
        if payload_length > MAX_PAYLOAD_BYTES {
            return Err(JournalError::PayloadTooLarge);
        }
        let total_length = HEADER_LENGTH
            .checked_add(payload_length)
            .ok_or(JournalError::LengthOverflow)?;
        if remaining < total_length {
            return Ok(JournalScan {
                records,
                valid_bytes: cursor,
                tail: JournalTail::IncompleteRecord,
            });
        }

        let payload_start = cursor + HEADER_LENGTH;
        let record_end = cursor + total_length;
        let payload = &bytes[payload_start..record_end];
        let stored_checksum = read_u32(&header[32..36]);
        let actual_checksum = crc32c_parts(&header[..32], payload);
        if stored_checksum != actual_checksum {
            return Err(JournalError::ChecksumMismatch { sequence });
        }

        records.push(JournalRecord {
            sequence,
            byte_offset,
            payload: payload.to_vec(),
        });
        cursor = record_end;
        expected_sequence = expected_sequence
            .checked_add(1)
            .ok_or(JournalError::LengthOverflow)?;
    }

    Ok(JournalScan {
        records,
        valid_bytes: cursor,
        tail: JournalTail::Clean,
    })
}

/// File-backed journal with serialized append and a durability barrier.
///
/// A successful append means the encoded record was written and
/// `sync_data` returned successfully. If any append or sync operation fails,
/// this instance is poisoned because the on-disk tail is uncertain; reopen it
/// to run recovery before accepting further writes.
pub struct FileJournal {
    state: std::sync::Mutex<FileJournalState>,
}

struct FileJournalState {
    file: std::fs::File,
    next_sequence: u64,
    poisoned: bool,
}

impl FileJournal {
    /// Opens or creates a journal and repairs only an incomplete final record.
    ///
    /// Complete-record corruption, unsupported formats, and oversized files
    /// are rejected. An incomplete tail is truncated to the last verified
    /// boundary and that truncation is synced before the journal is returned.
    pub fn open(path: impl AsRef<std::path::Path>) -> Result<Self, JournalError> {
        use std::io::{Read, Seek, SeekFrom};
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .map_err(io_error)?;
        let length = file.metadata().map_err(io_error)?.len();
        if length > MAX_JOURNAL_BYTES {
            return Err(JournalError::JournalTooLarge);
        }
        let mut bytes = Vec::with_capacity(length as usize);
        file.read_to_end(&mut bytes).map_err(io_error)?;
        let scan = scan_journal(&bytes)?;
        if scan.tail == JournalTail::IncompleteRecord {
            file.set_len(scan.valid_bytes as u64).map_err(io_error)?;
            file.sync_data().map_err(io_error)?;
        }
        let next_sequence = scan.records.last().map_or(Ok(1), |record| {
            record
                .sequence
                .checked_add(1)
                .ok_or(JournalError::LengthOverflow)
        })?;
        file.seek(SeekFrom::End(0)).map_err(io_error)?;
        Ok(Self {
            state: std::sync::Mutex::new(FileJournalState {
                file,
                next_sequence,
                poisoned: false,
            }),
        })
    }

    /// Appends one write-intent record and syncs journal data before success.
    pub fn append(&self, byte_offset: u64, payload: &[u8]) -> Result<u64, JournalError> {
        use std::io::{Seek, SeekFrom, Write};
        if payload.is_empty() {
            return Err(JournalError::EmptyPayload);
        }
        if payload.len() > MAX_PAYLOAD_BYTES {
            return Err(JournalError::PayloadTooLarge);
        }
        let mut state = self.state.lock().map_err(|_| JournalError::Poisoned)?;
        if state.poisoned {
            return Err(JournalError::Poisoned);
        }
        let sequence = state.next_sequence;
        let following_sequence = sequence
            .checked_add(1)
            .ok_or(JournalError::LengthOverflow)?;
        let record = JournalRecord {
            sequence,
            byte_offset,
            payload: payload.to_vec(),
        };
        let encoded = record.encode()?;
        let current_length = state.file.metadata().map_err(io_error)?.len();
        let new_length = current_length
            .checked_add(encoded.len() as u64)
            .ok_or(JournalError::LengthOverflow)?;
        if new_length > MAX_JOURNAL_BYTES {
            return Err(JournalError::JournalTooLarge);
        }

        let result = (|| {
            state.file.seek(SeekFrom::End(0)).map_err(io_error)?;
            state.file.write_all(&encoded).map_err(io_error)?;
            state.file.sync_data().map_err(io_error)?;
            Ok::<(), JournalError>(())
        })();
        if let Err(error) = result {
            state.poisoned = true;
            return Err(error);
        }
        state.next_sequence = following_sequence;
        Ok(sequence)
    }
}

fn io_error(error: std::io::Error) -> JournalError {
    JournalError::Io {
        kind: error.kind(),
        message: error.to_string(),
    }
}

fn read_u16(bytes: &[u8]) -> u16 {
    u16::from_le_bytes([bytes[0], bytes[1]])
}

fn read_u32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn read_u64(bytes: &[u8]) -> u64 {
    u64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ])
}

fn crc32c_parts(first: &[u8], second: &[u8]) -> u32 {
    let mut crc = !0_u32;
    for byte in first.iter().chain(second) {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = 0_u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0x82F6_3B78 & mask);
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::{JournalError, JournalRecord, JournalTail, scan_journal};

    fn record(sequence: u64, offset: u64, payload: &[u8]) -> JournalRecord {
        JournalRecord {
            sequence,
            byte_offset: offset,
            payload: payload.to_vec(),
        }
    }

    #[test]
    fn round_trips_a_single_record() {
        let original = record(1, 4096, b"durable-data");
        let encoded = original.encode().expect("encode record");
        let scan = scan_journal(&encoded).expect("scan journal");

        assert_eq!(scan.records, vec![original]);
        assert_eq!(scan.valid_bytes, encoded.len());
        assert_eq!(scan.tail, JournalTail::Clean);
    }

    #[test]
    fn scans_multiple_records_in_sequence() {
        let first = record(1, 0, b"first");
        let second = record(2, 512, b"second");
        let mut bytes = first.encode().expect("encode first");
        bytes.extend(second.encode().expect("encode second"));

        let scan = scan_journal(&bytes).expect("scan journal");
        assert_eq!(scan.records, vec![first, second]);
        assert_eq!(scan.tail, JournalTail::Clean);
    }

    #[test]
    fn reports_a_torn_header_as_incomplete_tail() {
        let encoded = record(1, 0, b"payload").encode().expect("encode record");
        let scan = scan_journal(&encoded[..12]).expect("scan partial header");

        assert!(scan.records.is_empty());
        assert_eq!(scan.valid_bytes, 0);
        assert_eq!(scan.tail, JournalTail::IncompleteRecord);
    }

    #[test]
    fn reports_a_torn_payload_without_accepting_it() {
        let encoded = record(1, 0, b"payload").encode().expect("encode record");
        let scan = scan_journal(&encoded[..encoded.len() - 1]).expect("scan partial payload");

        assert!(scan.records.is_empty());
        assert_eq!(scan.valid_bytes, 0);
        assert_eq!(scan.tail, JournalTail::IncompleteRecord);
    }

    #[test]
    fn rejects_payload_corruption() {
        let mut encoded = record(1, 0, b"payload").encode().expect("encode record");
        *encoded.last_mut().expect("payload byte") ^= 0x80;

        assert_eq!(
            scan_journal(&encoded),
            Err(JournalError::ChecksumMismatch { sequence: 1 })
        );
    }

    #[test]
    fn rejects_sequence_gaps() {
        let encoded = record(2, 0, b"payload").encode().expect("encode record");

        assert_eq!(
            scan_journal(&encoded),
            Err(JournalError::SequenceDiscontinuity {
                expected: 1,
                actual: 2
            })
        );
    }

    #[test]
    fn rejects_corrupt_complete_record_instead_of_treating_it_as_a_torn_tail() {
        let mut encoded = record(1, 0, b"payload").encode().expect("encode record");
        encoded[0] ^= 0x01;

        assert_eq!(scan_journal(&encoded), Err(JournalError::InvalidMagic));
    }

    #[test]
    fn rejects_empty_write_payload() {
        assert_eq!(record(1, 0, b"").encode(), Err(JournalError::EmptyPayload));
    }

    #[test]
    fn accepts_empty_journal() {
        let scan = scan_journal(&[]).expect("scan empty journal");

        assert!(scan.records.is_empty());
        assert_eq!(scan.valid_bytes, 0);
        assert_eq!(scan.tail, JournalTail::Clean);
    }

    #[test]
    fn file_journal_appends_and_recovers_sequence() {
        let path = std::env::temp_dir().join(format!(
            "rustdisk-journal-test-{}-{}.log",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        {
            let journal = super::FileJournal::open(&path).expect("open journal");
            assert_eq!(journal.append(512, b"one").expect("append one"), 1);
            assert_eq!(journal.append(1024, b"two").expect("append two"), 2);
        }
        {
            let journal = super::FileJournal::open(&path).expect("reopen journal");
            assert_eq!(journal.append(1536, b"three").expect("append three"), 3);
        }
        let bytes = std::fs::read(&path).expect("read journal");
        let scan = scan_journal(&bytes).expect("scan persisted journal");
        assert_eq!(scan.records.len(), 3);
        assert_eq!(scan.records[2].payload, b"three");
        std::fs::remove_file(path).expect("remove journal");
    }

    #[test]
    fn file_journal_repairs_only_an_incomplete_tail() {
        let path = std::env::temp_dir().join(format!(
            "rustdisk-journal-tail-{}-{}.log",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let complete = record(1, 0, b"complete").encode().expect("encode record");
        let mut bytes = complete.clone();
        bytes.extend_from_slice(&record(2, 8, b"partial").encode().expect("encode tail")[..12]);
        std::fs::write(&path, bytes).expect("write journal with torn tail");
        {
            let journal = super::FileJournal::open(&path).expect("recover journal");
            assert_eq!(
                journal.append(16, b"next").expect("append after recovery"),
                2
            );
        }
        let recovered = std::fs::read(&path).expect("read recovered journal");
        let scan = scan_journal(&recovered).expect("scan recovered journal");
        assert_eq!(scan.records.len(), 2);
        assert_eq!(scan.records[0].payload, b"complete");
        assert_eq!(scan.records[1].payload, b"next");
        std::fs::remove_file(path).expect("remove journal");
    }

    #[test]
    fn file_journal_serializes_concurrent_appends() {
        let path = std::env::temp_dir().join(format!(
            "rustdisk-journal-concurrent-{}-{}.log",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let journal = std::sync::Arc::new(super::FileJournal::open(&path).expect("open journal"));
        let workers: Vec<_> = (0..8_u64)
            .map(|index| {
                let journal = std::sync::Arc::clone(&journal);
                std::thread::spawn(move || {
                    journal
                        .append(
                            index * 512,
                            &[u8::try_from(index).expect("worker index"); 32],
                        )
                        .expect("concurrent append")
                })
            })
            .collect();
        let mut sequences: Vec<_> = workers
            .into_iter()
            .map(|worker| worker.join().expect("worker"))
            .collect();
        sequences.sort_unstable();
        assert_eq!(sequences, (1..=8).collect::<Vec<_>>());
        drop(journal);
        let bytes = std::fs::read(&path).expect("read journal");
        let scan = scan_journal(&bytes).expect("scan journal");
        assert_eq!(scan.records.len(), 8);
        std::fs::remove_file(path).expect("remove journal");
    }
}
