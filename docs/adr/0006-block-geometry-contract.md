# ADR-0006: Validate block geometry in the shared core crate

- Status: Accepted
- Date: 2026-12-26
- Decision owners: RustDisk maintainers

## Context

The virtual-disk and iSCSI layers will accept logical block addresses and block counts from remote initiators. Incorrect range arithmetic can cause out-of-bounds reads/writes, data exposure, or memory-safety problems in downstream code. The same rules must be applied consistently before any storage backend is introduced.

The logical sector size is still an open compatibility decision. The core should validate geometry without silently selecting a product-wide sector size.

## Decision

Add platform-independent BlockGeometry, BlockRange, and ByteRange types to rustdisk-core.

The implementation shall:
- Reject zero capacity and zero logical block size.
- Require capacity to be an exact multiple of logical block size.
- Use checked arithmetic for LBA end, byte offset, and byte length.
- Reject any range extending beyond capacity.
- Permit a zero-length range only when its start is at or before the exact end of the device.
- Leave supported sector-size selection to later compatibility testing.

This layer performs validation and conversion only. It performs no file, device, network, or operating-system I/O.

## Options considered

1. Duplicate range checks in each storage and protocol component. Rejected because duplicated rules can diverge.
2. Hard-code 512-byte sectors immediately. Rejected because initiator compatibility has not been demonstrated.
3. Hard-code 4096-byte sectors immediately. Rejected for the same reason.
4. Put the validation in the shared core crate and keep sector size configurable. Accepted.

## Consequences

- Storage and protocol components can share one bounds-checking contract.
- New code should call this validation before forming backend byte offsets and lengths.
- The virtual block backend, COW mapping, and iSCSI command handlers are still unimplemented.
- Tests cover alignment, normal conversion, last-block access, end-of-device empty ranges, bounds failures, and LBA overflow.

## Validation

cargo test --workspace --all-targets --locked, cargo fmt --all -- --check, and cargo clippy --workspace --all-targets --locked -- -D warnings run in CI on Windows and Ubuntu.
