//! Transaction-aware write-ahead journal framing and validation.
//!
//! This module defines the transaction protocol layer. It does not perform
//! file I/O, replay image writes, or claim power-loss durability.

use std::error::Error;
use std::fmt;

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
    pub incomplete_tail: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransactionError {
    InvalidMagic,
    UnsupportedVersion(u16),
    UnknownRecordKind(u16),
    ZeroSequence,
    SequenceDiscontinuity { expected: u64, actual: u64 },
    ZeroTransactionId,
    InvalidRecordShape,
    PayloadTooLarge,
    JournalTooLarge,
    ChecksumMismatch { sequence: u64 },
    NestedTransaction,
    MissingTransaction,
    TransactionIdMismatch,
    CommitSummaryMismatch,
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
        incomplete_tail,
    })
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
}
