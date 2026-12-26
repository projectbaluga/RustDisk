# ADR-0008: Versioned journal record framing

- Status: Accepted for the format/scanner prototype; durability protocol remains open
- Date: 2026-12-26

## Context

Writable image support must not acknowledge data before the required recovery information is durable. Before implementing platform-specific file I/O, the project needs a deterministic, versioned record format that can detect malformed records, sequence gaps, checksum failures, and incomplete trailing appends.

## Decision

Introduce a version-1 write-record format with a fixed 36-byte little-endian header, a non-empty replacement payload, contiguous sequence numbers, and CRC-32C over the header fields (excluding the checksum field) plus payload.

Implement only:
- in-memory record encoding;
- sequential journal scanning;
- checksum and sequence validation;
- explicit incomplete-tail reporting and last-valid-byte boundary.

Do not implement journal truncation, replay, image mutation, or durability claims in this decision.

## Consequences

- The format is deterministic and independently testable without platform-specific I/O.
- A complete corrupted record is distinguished from an incomplete trailing record.
- The next ADR must define append serialization, durability barriers, commit/checkpoint semantics, replay idempotence, and safe journal retirement.
- The raw image reader remains read-only until those guarantees are implemented and fault-tested.
