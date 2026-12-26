# ADR-0007: Add a read-only raw-image reader

- Status: Accepted
- Date: 2026-12-26
- Decision owners: RustDisk maintainers

## Context

The storage prototype needs a minimal backing-image implementation that can be tested without introducing a write path or committing to a proprietary container. Range validation is already centralized in the shared core crate.

The host I/O design requires explicit offsets, bounded transfers, short-read handling, and concurrency without a shared mutable file cursor.

## Decision

Add the rustdisk-image crate with a read-only raw-image reader.

The reader shall:
- Open regular image files without granting write access.
- Capture file capacity and validate it against the configured logical block size.
- Reuse BlockGeometry for every LBA range check.
- Require an exact-size destination buffer.
- Use positional reads and retry short reads until complete.
- Return UnexpectedEof if the file ends before the validated read completes.
- Support concurrent independent reads without sharing a mutable seek cursor.
- Expose no write, truncate, resize, or flush API.

On Windows, the open-sharing mode allows readers while rejecting concurrent write/delete handles. On Unix, deployment permissions and image-version ownership remain responsible for preventing external writers.

## Consequences

- The base-image read path has a small, dependency-free implementation and test boundary.
- Read calls do not modify the backing file.
- This is not a complete virtual block device and does not implement caching, overlays, journaling, write-back, or network serving.
- The reader does not claim power-loss durability or protection against external file mutation on Unix.
- Writable image support requires a separate transaction and flush design with fault-injection tests.

## Validation

Run workspace formatting, tests, and Clippy on Windows and Ubuntu. Tests cover geometry capture, exact reads, mismatched buffers, out-of-bounds ranges, unaligned image sizes, end-of-image empty reads, and concurrent positional reads.
