# ADR-0008: Versioned journal record framing

- Status: Accepted for record framing and single-process file-backed append prototype; full durability protocol remains open
- Date: 2026-12-26

## Context

Writable image support must not acknowledge data before the required recovery information is durable. Before implementing platform-specific file I/O, the project needs a deterministic, versioned record format that can detect malformed records, sequence gaps, checksum failures, and incomplete trailing appends.

## Decision

Introduce a version-1 write-record format with a fixed 36-byte little-endian header, a non-empty replacement payload, contiguous sequence numbers, and CRC-32C over the header fields (excluding the checksum field) plus payload.

Implement record encoding and scanning, plus a file-backed append prototype that serializes writes within one process, calls `sync_data` before returning success, recovers sequence numbers on open, and repairs only an incomplete trailing record. Enforce bounded record/file sizes and poison the instance after uncertain write/flush failures.

Do not implement image replay, commit/checkpoint/retirement, cross-process locking, or image mutation in this decision. The prototype is not a complete power-loss guarantee.

## Consequences

- The format is deterministic and independently testable without platform-specific I/O.
- A complete corrupted record is distinguished from an incomplete trailing record.
- The next ADR must define append serialization, durability barriers, commit/checkpoint semantics, replay idempotence, and safe journal retirement.
- The raw image reader remains read-only until those guarantees are implemented and fault-tested.
