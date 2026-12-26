# RustDisk Storage Design

Version 1.2 | Initial read-only raw-image component implemented; writable storage is not implemented.

## Goals

Serve a virtual block device from a server image; keep shared base read-only for normal clients; redirect writes into independent per-client overlays; support persistent/disposable policies; define atomicity, ordering, flush and recovery; detect corruption and isolate failure.

## Initial backing strategy

Start with raw disk image files for the prototype. Raw images are transparent and interoperable. Do not commit to a proprietary container before iSCSI and block behavior are proven.

A future native format may add metadata, snapshots, checksums, compression or deduplication. It requires a versioned spec, migration path and recovery tools.

## Block model

A virtual disk has a stable disk ID, immutable image-version ID, capacity, logical sector size, overlay mapping granularity, client/session identity and write policy.

Logical sector size need not equal internal COW granularity. Candidate 4 KiB mapping granularity is not final.

The shared core crate provides an initial platform-independent geometry contract:
- Capacity must be non-zero.
- Logical block size must be non-zero.
- Capacity must be an exact multiple of logical block size.
- LBA range addition uses checked arithmetic.
- Non-empty ranges must fit entirely within device capacity.
- Valid LBA ranges are converted to byte offset/length using checked multiplication.
- Empty ranges are allowed at or before the exact end of the device.

The geometry primitive does not select a fixed sector size and does not perform I/O. The rustdisk-image crate opens regular raw-image files read-only, captures their capacity at open, and performs bounded positional reads using this geometry contract. It requires an exact-size destination buffer and reports short reads as errors. Actual supported logical block sizes remain subject to initiator and hardware validation.

Before any storage operation, validate range arithmetic, capacity, alignment, transfer-size limits, permissions, and image/overlay generation. The current image reader does not expose writes, flush operations, overlay support, or image mutation.

## Raw-image reader boundary

The current read-only reader is a first prototype, not a complete storage engine:
- It opens a regular image file without write access.
- On Windows, its open-sharing mode permits other readers but denies concurrent write/delete handles while it is open.
- On Unix, the handle itself is read-only; deployment permissions and image-version ownership must prevent external writers.
- Reads use explicit file offsets, support short-read loops, and do not share a mutable seek cursor between concurrent callers.
- A caller must provide a buffer exactly equal to the validated block-range length.
- The initial implementation does not cache data, modify the image, provide crash recovery, or prove power-loss durability.

## Read resolution

1. Validate session and image version.
2. Resolve client's overlay map.
3. Read mapped overlay blocks.
4. Read unmapped blocks from immutable base.
5. Return zeroes for explicitly discarded blocks according to the virtual-disk contract.
6. Consult cache only with correct image-version and overlay-generation keys.
7. Validate metadata/data integrity where configured.

Do not fall through to a different image version after promotion.

## Write path

A normal client write must be associated with exactly one overlay; allocate/write there; persist data and metadata in recoverable order; publish mapping atomically; acknowledge only after the specified durability condition; never modify the base.

Use read-only policy for base access plus restrictive filesystem ACLs and code-level write rejection.

## Durability contract

Define what WRITE acknowledgement guarantees; what SYNCHRONIZE CACHE/flush guarantees; FUA handling; whether data and metadata are durable before acknowledgement; ordering rules; mapping to Windows host flush operations; and failure classes covered (process crash, OS crash, power loss, device failure).

Do not claim power-loss durability unless the full filesystem/controller/device path supports it. Start with conservative journaled writes. Batching is allowed only if it preserves the same guarantees.

## Journal and recovery

Candidate transaction:
1. Allocate transaction ID and extent.
2. Write data and checksum.
3. Flush data as required.
4. Append journal mapping record.
5. Flush journal.
6. Publish mapping generation atomically.
7. Acknowledge at required durability point.

This is a design sketch, not a finalized format.

Recovery detects incomplete transactions, safely reclaims unreferenced extents, validates journal/checksums, avoids partial mappings, quarantines corrupt overlays, preserves base, and produces actionable logs.

## Overlay lifecycle

- **Disposable:** fresh overlay per session/reset; discard only after controlled disconnect and policy check.
- **Persistent:** retain across supported reboots.
- **Maintenance:** isolated writable branch; promote to new immutable image version after validation.

Reset requires client disconnect and exclusive overlay ownership. Destructive actions require authorization and audit.

## Snapshots and image versions

Image versions are immutable. Sessions pin one version. Snapshots are immutable refs or COW checkpoints. Promotion changes catalog reference for future sessions, not active base content. Garbage collection accounts for active sessions, snapshots and backups.

## Cache constraints

Start with bounded read cache. Keys include image version and block identity; overlay keys include client/overlay generation. Never return old-version data. Invalidate/version-bump on promotion/reset. Cache is disposable; correctness cannot depend on it. Do not acknowledge durable writes only because they entered volatile cache. Measure hit ratio, eviction, memory pressure and latency. Evaluate persistent NVMe cache after recovery rules.

## Capacity, failure and concurrency

Enforce per-overlay/global quotas and recovery headroom. Alert before exhaustion. Full write-back fails writes clearly; never drops or redirects writes to base. Prefer safe read-only/disconnected state. Never auto-delete persistent client data. One authoritative writer per overlay. Multiple clients may read same immutable base. Reset synchronizes with disconnect. Multi-server sharing is out of MVP. In-memory indexes must be reconstructable or verifiable.

## Required tests

Mapping/transaction unit tests; property tests against reference block device; randomized workloads; multi-client isolation; restart/replay; fault injection at every persistence step; checksum corruption; base hash comparison; full storage, short write, flush failure and I/O error tests.

## Open decisions

Logical sector size; mapping granularity; extent/journal layout; metadata index; sparse vs preallocated backing; Windows I/O mode/alignment; snapshot/GC design; checksums/compression; native container timing. Record selections in ADR and format spec.
