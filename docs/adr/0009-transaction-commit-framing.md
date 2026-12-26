# ADR-0009: Transaction commit framing

- Status: Accepted for in-memory protocol framing; durable append and replay remain open
- Date: 2026-12-26

## Context

The existing write-record journal can validate individual records but cannot distinguish an acknowledged transaction from an incomplete group of writes. Replaying individual write records would risk applying an operation that was never committed by its caller.

## Decision

Introduce a separate versioned transaction framing protocol with Begin, Write, and Commit records. Records use a global contiguous sequence, a nonzero transaction identifier, per-record CRC-32C, and a commit summary containing write count and a digest of ordered write intents. Transactions cannot interleave. The scanner returns only fully committed transactions; an uncommitted transaction remains pending and is never eligible for replay.

Keep this implementation in-memory only. Do not add writable image access or imply durable commit semantics until platform-specific append barriers, idempotent replay, checkpoints, journal retirement, cross-process exclusivity, and fault-injection tests are complete.

## Consequences

- The journal has an explicit commit boundary.
- Complete corruption is distinguishable from an incomplete trailing append.
- The transaction digest detects a mismatched or incomplete write set in addition to per-record frame checksums.
- The next stage must define how image generations make replay idempotent and how checkpoints are durably ordered before journal retirement.
