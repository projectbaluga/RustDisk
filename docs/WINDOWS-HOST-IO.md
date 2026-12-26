# RustDisk Windows Host I/O Design

Version 0.1-draft | Proposed design and experiment plan; no I/O mode has been selected.

## 1. Objective

Define safe, measurable random-access block I/O on the initial Windows 11 Pro x64 host. The backend serves concurrent iSCSI reads/writes, image files, per-client overlays, journals, and flush operations without confusing application cache, Windows file cache, and device cache.

## 2. Platform references

- CreateFileW: https://learn.microsoft.com/windows/win32/api/fileapi/nf-fileapi-createfilew
- File Buffering: https://learn.microsoft.com/windows/win32/fileio/file-buffering
- Flushing Buffered I/O: https://learn.microsoft.com/en-us/windows/win32/fileio/flushing-system-buffered-i-o-data-to-disk
- Overlapped Operations: https://learn.microsoft.com/en-us/windows/win32/devio/overlapped-operations
- FlushFileBuffers: https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-flushfilebuffers

These APIs describe host behavior; they do not guarantee every drive/controller honors power-loss flushes identically.

## 3. Storage abstraction

Define a platform-neutral interface before choosing the Windows implementation:
- capacity
- read_at(offset, buffer)
- write_at(offset, buffer)
- flush(data and required metadata)
- alignment_requirements
- close_and_validate_shutdown

Requirements:
- Use explicit offsets; avoid a shared mutable file cursor for concurrent access.
- Validate offset plus length with checked arithmetic.
- Never write beyond registered virtual capacity.
- Define short-read/short-write retry behavior.
- Do not report completion until OS I/O actually completes.
- Buffers used by overlapped operations remain alive and unchanged until completion.
- Retain native error codes for diagnostics without leaking sensitive host paths to clients.

## 4. Candidate Windows APIs and modes

### Buffered I/O baseline
Start with standard buffered file I/O as the correctness baseline. Measure interaction with Windows Cache Manager and RustDisk cache. It may duplicate cache, increase memory pressure, or delay writes, but offers a reference implementation.

### Overlapped I/O
Evaluate CreateFileW with FILE_FLAG_OVERLAPPED and ReadFile/WriteFile using independent OVERLAPPED contexts and explicit offsets. Evaluate I/O completion ports for concurrency. Each operation owns its buffer/context until completion. Cancellation/shutdown must not free in-flight memory.

Do not assume Tokio file APIs have a particular native strategy without checking behavior on the target Windows version. Benchmark actual I/O.

### Unbuffered I/O
Evaluate FILE_FLAG_NO_BUFFERING only after querying alignment. Microsoft documents alignment requirements for buffer address, file offset, and transfer length. Do not hard-code 512 or 4096 as universal. Query/report actual filesystem/device requirements where available and test each supported storage stack.

### Write-through and flush
FILE_FLAG_WRITE_THROUGH and FILE_FLAG_NO_BUFFERING are independent. Microsoft notes hardware support for write-through is not universal. FlushFileBuffers flushes Windows buffered file data, but the full power-loss guarantee still depends on filesystem, storage controller, device firmware/cache, and power-loss protection.

Therefore:
- Implement explicit flush at the storage abstraction.
- Do not treat close as a substitute for explicit flush.
- Test payload and journal ordering.
- Document the exact failure model guaranteed.
- Recommend power-loss-protected storage/UPS where required.

## 5. Experiment matrix

| Mode | Measure | Risks/constraints |
|---|---|---|
| Buffered synchronous | Simple baseline, alignment behavior | May serialize or duplicate cache |
| Buffered overlapped | Concurrent I/O with Windows cache | Buffer lifetime and completion logic |
| Unbuffered overlapped | Cache control and potential throughput | Strict alignment and device/filesystem variation |
| Write-through | Delayed system writes | Latency; hardware may not honor all guarantees |
| Memory-mapped | Read efficiency | Coherency/page-fault/persistence complexity |

No mode is selected until correctness and workload-specific performance data exist.

## 6. File and volume policy

For early prototypes:
- Use a dedicated local NTFS volume on known SSD/NVMe test hardware.
- Do not use a network share as primary data path.
- Keep image/overlay data separate from OS volume when practical.
- Use restrictive ACLs and exclusive ownership.
- Prevent other applications from modifying active image/overlay files.
- Record filesystem, allocation unit, device model/firmware, and free space.
- Avoid broad antivirus exclusions; test and document narrowly scoped operational guidance.

## 7. Image and overlay I/O

Base image opens under read-only serving policy for ordinary clients. Overlay writes use explicit allocation and mapping transactions. Journal metadata and payload durability follow a defined transaction. Volatile application cache is never the only copy of an acknowledged durable write. Full-volume and failed-flush conditions fail safely.

Sparse/preallocated allocation and file growth require benchmarking and crash testing. Atomic image promotion requires a Windows-specific rename/handle/flush design; a simple pointer update is not assumed durable without tests.

## 8. Concurrency model

Avoid a single global mutex around all block I/O. Use bounded per-device/overlay queues and explicit ownership. Immutable base reads may be concurrent. Mapping updates require synchronization and atomic publication. One writer per overlay. Shutdown stops new work, drains/cancels by policy, flushes durable state, then closes handles.

## 9. Required experiments

1. Sequential/random reads and writes on local NVMe using buffered synchronous I/O.
2. Same workload with buffered overlapped I/O.
3. Test unbuffered overlapped only after querying alignment.
4. Measure CPU, memory, throughput, p50/p95/p99 latency, and queue depth.
5. Validate FlushFileBuffers/write-through behavior on each test device.
6. Terminate process during payload and journal writes.
7. Reboot/crash host in controlled test environment.
8. Fill backing volume and simulate short writes/flush errors.
9. Repeat on Windows 11 Pro and optional Windows Server if later supported.

## 10. Decision gate

Choose the backend based on correctness, tail latency, concurrency, CPU/memory cost, and recovery—not on the assumption that unbuffered I/O is always faster. Record choice in an ADR and publish tested hardware/filesystem constraints.
