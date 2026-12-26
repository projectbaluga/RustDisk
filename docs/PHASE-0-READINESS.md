# RustDisk Phase 0 Readiness and Open Decisions

Version 0.4 | Snapshot: 2026-12-26

## 1. Purpose

Track whether RustDisk is ready to move from planning into subsystem implementation. Documentation completion is not the same as technical feasibility. Phase 0 closes only when critical unknowns have owners, tests, and decisions.

## 2. Work completed in repository

| Area | Artifact | Status |
|---|---|---|
| Product scope | PRD | Draft committed |
| Testable requirements | SRS | Draft committed |
| High-level system boundaries | Architecture | Draft committed |
| Storage model | COW/storage design | Draft committed |
| Core storage primitive | Checked geometry and LBA range conversion | Implemented; Windows and Ubuntu CI passed |
| Image access | Read-only raw-image reader | Implemented; Windows and Ubuntu CI passed |
| iSCSI/SCSI | Protocol specification | Draft committed |
| Windows host I/O | Windows I/O design | Draft committed |
| Boot feasibility | Physical Windows boot PoC plan | Draft committed |
| Dependency risk | Dependency/license audit | Initial candidate review |
| OS/hardware scope | Compatibility matrix | Proposed matrix |
| Hardware planning | RustDisk hardware sizing | Initial lab profiles drafted |
| Quality assurance | Test strategy | Draft committed |
| Architecture governance | ADRs | Initial decisions committed |
| Build foundation | Minimal Cargo workspace | Created |
| Rust CI | Windows and Ubuntu checks | Passed |
| Documentation CI | Whitespace and relative-link checks | Passed |

## 3. Current truth

- The shared core crate now validates non-zero disk capacity, logical block size, capacity alignment, LBA addition, range bounds, and LBA-to-byte conversion.
- The rustdisk-image crate provides bounded read-only raw-image reads using explicit offsets; it does not expose writes, flush operations, overlays, or a network block service.
- The server executable remains a placeholder.
- There are no third-party Rust runtime dependencies in the workspace.
- No DHCP, ProxyDHCP, TFTP, iPXE control, iSCSI target, writable SCSI block service, COW overlay, write-back journal, dashboard, or Windows service is implemented.
- No physical Windows 11 network boot has been demonstrated.
- No storage durability guarantee has been empirically validated.
- No end-to-end performance benchmark has been run.
- The Rust project license is not selected.
- Candidate dependency licenses and Windows support remain under review.
- CI validates only code and tests in the early scaffold, not network boot or storage behavior.

## 4. Critical decisions still open

| Decision | Current position | Evidence required |
|---|---|---|
| Windows 11 network boot path | iPXE SAN/iBFT is an experiment, not a guarantee | Physical end-to-end boot on selected Windows build/NIC |
| iSCSI target implementation | No library approved | Protocol matrix, Windows CI, license/security audit |
| SCSI command profile | Candidate baseline documented | Capture actual commands from initiators/boot tests |
| Windows host I/O mode | No mode selected | Buffered/overlapped/unbuffered benchmark and recovery tests |
| Overlay file format | Not finalized | Transaction model, crash injection, recovery proof |
| Sector size/mapping granularity | Not finalized | Client compatibility and storage benchmarks |
| Project license | Not selected | Owner decision and distribution model review |
| First supported hardware matrix | Not supplied/recorded | Physical server/client inventory and repeated tests |
| Secure Boot | Out of initial PoC gate | Signing/trust-chain plan and compatible artifact |
| Maximum client count | Not claimed | Load tests on named hardware and workload |

## 5. Exit checklist for Phase 0

- [x] PRD and initial MVP scope committed.
- [x] SRS includes IDs and verification methods.
- [x] Architecture boundaries and critical path documented.
- [x] COW and durability model drafted.
- [x] iSCSI/SCSI protocol review matrix drafted.
- [x] Windows host I/O experiment plan drafted.
- [x] Physical Windows boot PoC plan drafted.
- [x] Dependency/license candidate audit drafted.
- [x] Compatibility matrix drafted.
- [x] RustDisk hardware planning and lab profiles drafted.
- [x] Initial ADRs committed.
- [x] Minimal Cargo workspace created.
- [x] Rust CI passes on Windows and Ubuntu (formatting, tests, Clippy).
- [x] Documentation CI passes (whitespace and relative-link checks).
- [ ] Project license approved and added.
- [ ] Candidate iSCSI implementation passes a real Windows build and protocol review.
- [ ] First physical server/client/NIC inventory recorded against the RustDisk test profile.
- [ ] Physical Windows boot PoC produces a GO, CONDITIONAL GO, or NO-GO report.

Phase 0 is **partially complete**, not closed. Do not proceed to broad production implementation while the final four gates remain unresolved.

## 6. CI evidence

- Rust checks: https://github.com/projectbaluga/RustDisk/actions/runs/51888260414
- Documentation checks: https://github.com/projectbaluga/RustDisk/actions/runs/51888260411

These successful runs validate the documented scaffold and current checked core primitives after the respective workflow commits. They do not validate iSCSI, PXE, Windows boot, COW, write-back durability, or production suitability.

## 7. Immediate next actions

1. Use docs/HARDWARE-SIZING.md as the initial server, client, storage, and network planning reference; record measured deviations.
2. Audit candidate iSCSI implementations for exact license, Windows build, protocol coverage, and maintenance.
3. Decide the RustDisk project license before accepting outside contributions or distributing binaries.
4. Run the physical boot experiment with a disposable target using the selected RustDisk test profile.
5. Define and fault-test the writable-image transaction and flush contract before implementing any write path.
