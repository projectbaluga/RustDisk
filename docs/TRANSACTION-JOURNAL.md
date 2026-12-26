# Transaction Journal Protocol

Version 1 | 2026-12-26

## Purpose and current implementation boundary

This protocol separates a complete transaction from a sequence of individually valid write records. A transaction is eligible for replay only after its commit marker and write summary validate. The implementation in `rustdisk-image::transaction` currently provides deterministic encoding and scanning only. It does not append records to disk, apply image writes, or provide a durability guarantee.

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

## Recovery contract to implement next

The eventual file-backed writer must preserve this ordering:

1. Append Begin and all Write records.
2. Flush the journal through the platform durability barrier.
3. Append Commit and flush again.
4. Only after a validated durable Commit may the caller be told the transaction is committed.
5. Replay committed transactions in global sequence order, using idempotent image-write semantics.
6. Do not retire journal records until image application and the checkpoint that records the applied generation are durably ordered.

This document does not claim that a successful operating-system sync guarantees survival of every hardware or controller failure. That requires platform-specific testing. Image mutation remains disabled until replay, checkpointing, exclusive ownership, and fault-injection tests are implemented.
