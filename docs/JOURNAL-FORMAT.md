# Journal Record Format

Version 1 | 2026-12-26

## Scope

This document specifies the first on-disk record framing proposal and the implemented in-memory encoder/scanner. It does **not** claim durable append, atomicity, flush ordering, image replay, or power-loss safety. Those require a separate platform I/O implementation and fault-injection evidence.

## Record layout

All integers are little-endian. Each record has a 36-byte fixed header followed by a non-empty payload.

| Offset | Length | Field |
|---:|---:|---|
| 0 | 8 | Magic: `RUSTJNL1` |
| 8 | 2 | Format version: 1 |
| 10 | 2 | Record kind: 1 (write payload) |
| 12 | 8 | Sequence number, starting at 1 |
| 20 | 8 | Target image byte offset |
| 28 | 4 | Payload length |
| 32 | 4 | CRC-32C |
| 36 | variable | Replacement bytes |

CRC-32C covers header bytes 0–31 followed by the complete payload. The checksum field itself is excluded.

## Scanner rules

- A complete record must have the supported magic, version, and kind.
- Sequence numbers must be contiguous, beginning at one.
- Empty payloads are invalid.
- A complete record with a checksum mismatch is corruption, not a torn tail.
- A trailing partial header or payload is reported as an incomplete tail.
- The scanner returns the byte offset through the last complete, verified record.
- The scanner never truncates, mutates, or replays the journal.

## File-backed append prototype

`FileJournal` adds a single-process, mutex-serialized append API. It opens or creates a journal, scans it at startup, truncates only an incomplete final record to the last verified boundary, and syncs that repair before accepting new appends. Each append writes a complete encoded record and calls `sync_data` before returning its sequence number. A write or sync error poisons the in-memory journal instance; callers must close and reopen it to re-scan before further writes.

The prototype enforces a 16 MiB maximum payload and a 256 MiB journal-file limit. The file must have one owning process: cross-process locking is not implemented. The API does not apply records to an image, does not implement commit/checkpoint/retirement, and does not claim that the backing device or storage controller honors power-loss guarantees beyond the operating system's successful sync result. The raw image remains read-only.

## Required next-stage durability contract

Before writable image I/O is enabled, the file-backed journal must prove:

1. A record is fully written and the journal's required durability barrier succeeds before its write is acknowledged.
2. Image application and journal retirement are ordered so recovery can distinguish committed, pending, and already-applied transactions.
3. A torn final append can be handled without silently skipping corruption in earlier records.
4. Flush failure is returned to the caller and is never converted into success.
5. Recovery is idempotent across repeated process crashes.
6. Concurrent writers receive a single serialized sequence and cannot interleave record bytes.
7. Disk-full, short-write, process termination, and simulated power-loss boundaries are tested.

The exact commit marker, checkpoint, and journal truncation protocol remains intentionally open until the platform I/O layer is designed and tested.
