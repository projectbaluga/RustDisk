# Transaction Journal Protocol

Version 1 | 2026-12-26

## Purpose and current implementation boundary

This protocol separates a complete transaction from a sequence of individually valid write records. A transaction is eligible for replay only after its commit marker and write summary validate. The implementation in `rustdisk-image::transaction` provides deterministic encoding and scanning plus a file-backed transaction append path. The writer syncs Begin and Write frames before appending and syncing Commit. It returns committed transactions during open for a separate recovery layer; it does not apply image writes, checkpoint applied generations, or provide a guarantee against every hardware power-loss scenario.

## Record framing

All integers are little-endian. Each record contains a 52-byte header followed by its payload.

| Offset | Length | Field |
|---:|---:|---|
| 0 | 8 | Magic: `RUSTTXN1` |
| 8 | 2 | Format version: 1 |
| 10 | 2 | Kind: 1 begin, 2 write, 3 commit |
| 12 | 8 | Global sequence number, starting at 1 |
| 20 | 16 | Nonzero transaction identifier |
| 36 | 8 | Image byte offset (write records only) |
| 44 | 4 | Payload length |
| 48 | 4 | CRC-32C |
| 52 | variable | Payload |

The frame checksum covers header bytes 0–47 followed by the complete payload. The checksum field is excluded. Payloads are limited to 16 MiB; the scanner rejects journals larger than 256 MiB.

## Transaction lifecycle

1. **Begin:** starts one transaction. Its payload and byte offset are zero.
2. **Write:** adds one non-empty replacement range to the active transaction.
3. **Commit:** closes the active transaction. Its eight-byte payload contains the number of write records (u32) and a transaction digest (u32).

The transaction digest is CRC-32C over the concatenation of each write's byte offset (u64), payload length (u32), and payload bytes, in record order. The frame checksum independently protects each record. Only a transaction with a matching commit summary is returned as committed by the scanner.

Transactions cannot interleave. Global record sequence numbers are contiguous across all transaction records. Transaction identifiers must be nonzero. A fully framed transaction without a commit marker remains pending and is not eligible for replay. The scanner reports the byte offset of that transaction's Begin record so recovery can discard the entire uncommitted transaction before accepting later appends. This is distinct from the valid-byte boundary: the latter includes fully framed records belonging to the pending transaction. A partial final record is reported as an incomplete tail. Corruption in any complete record is an error and must not be silently truncated.

## File-backed writer behavior

`FileTransactionJournal::open` validates the journal and returns previously committed transactions in sequence order. A pending transaction is truncated from its Begin record, including any incomplete final frame. Sequence recovery resumes after the last committed record, not after discarded pending records. Complete-record corruption is rejected. `append_transaction` serializes in-process callers and performs two data barriers: one after Begin plus all Write frames, and one after Commit. A failed I/O or sync operation poisons that handle. If the Commit sync fails, the outcome is uncertain; close and reopen to determine whether the commit marker survived. The file handle acquires an exclusive operating-system lock before scanning or repairing the journal and retains it for the lifetime of the writer. A second opener receives a locked error instead of reading, truncating, or appending concurrently. The lock is released when the handle is dropped. This lock coordinates processes using the same local filesystem locking semantics; network filesystems must be validated separately.

## Recovery contract to implement next

The eventual file-backed writer must preserve this ordering:

1. Replay committed transactions returned by open in global sequence order, using idempotent image-write semantics.
2. Do not retire journal records until image application and the checkpoint that records the applied generation are durably ordered.

This document does not claim that a successful operating-system sync guarantees survival of every hardware or controller failure. That requires platform-specific testing. Image mutation remains disabled until replay and checkpointing are implemented and fault-injection tests validate the complete recovery path.
