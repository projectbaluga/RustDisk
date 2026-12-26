# RustDisk Phase 0 Readiness and Open Decisions

Version 0.2 | Snapshot: 2026-12-26

## 1. Purpose

Track whether RustDisk is ready to move from planning into subsystem implementation. Documentation completion is not the same as technical feasibility. Phase 0 closes only when critical unknowns have owners, tests, and decisions.

## 2. Work completed in repository

| Area | Artifact | Status |
|---|---|---|
| Product scope | PRD | Draft committed |
| Testable requirements | SRS | Draft committed |
| High-level system boundaries | Architecture | Draft committed |
| Competitive direction | CCBoot comparison | Initial inventory |
| Storage model | COW/storage design | Draft committed |
| iSCSI/SCSI | Protocol specification | Draft committed |
| Windows host I/O | Windows I/O design | Draft committed |
| Boot feasibility | Physical Windows boot PoC plan | Draft committed |
| Dependency risk | Dependency/license audit | Initial candidate review |
| OS/hardware scope | Compatibility matrix | Proposed matrix |
| Hardware sizing baseline | CCBoot reference hardware profiles | Captured from public CCBoot wiki |
| Quality assurance | Test strategy | Draft committed |
| Architecture governance | ADRs | Initial decisions committed |
| Build foundation | Minimal Cargo workspace | Created |
| Rust CI | Windows and Ubuntu checks | Passed |
| Documentation CI | Whitespace and relative-link checks | Passed |

## 3. Current truth

- The workspace contains only a shared core crate and a placeholder server executable.
- There are no third-party Rust runtime dependencies in the workspace.
- No DHCP, ProxyDHCP, TFTP, iPXE control, iSCSI target, SCSI block service, virtual disk engine, COW overlay, write-back journal, dashboard, or Windows service is implemented.
- No physical Windows 11 diskless boot has been demonstrated.
- No storage durability guarantee has been empirically validated.
- No CCBoot comparison benchmark has been run.
- The Rust project license is not selected.
- Candidate dependency licenses and Windows support remain under review.
- CI validates only the minimal Rust scaffold and documentation, not network boot or storage behavior.

## 4. Critical decisions still open

| Decision | Current position | Evidence required |
|---|---|---|
| Windows 11 diskless boot path | iPXE SAN/iBFT is an experiment, not a guarantee | Physical end-to-end boot on selected Windows build/NIC |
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
- [x] CCBoot server/client/network/storage hardware references captured for planning and lab profiles.
- [x] Initial ADRs committed.
- [x] Minimal Cargo workspace created.
- [x] Rust CI passes on Windows and Ubuntu (formatting, tests, Clippy).
- [x] Documentation CI passes (whitespace and relative-link checks).
- [ ] Project license approved and added.
- [ ] Candidate iSCSI implementation passes a real Windows build and protocol review.
- [ ] First physical server/client/NIC inventory recorded against the CCBoot-derived reference profile.
- [ ] Physical Windows boot PoC produces a GO, CONDITIONAL GO, or NO-GO report.

Phase 0 is **partially complete**, not closed. Do not proceed to broad production implementation while the final four gates remain unresolved.

## 6. CI evidence

- Rust checks: https://github.com/projectbaluga/RustDisk/actions/runs/51884010196
- Documentation checks: https://github.com/projectbaluga/RustDisk/actions/runs/51884010197

These successful runs validate the repository scaffold only. They do not validate iSCSI, PXE, Windows boot, COW, write-back durability, or production suitability.

## 7. Immediate next actions

1. Use docs/REFERENCE-HARDWARE-PROFILES.md as the default server, client, storage, and network sizing reference; record only deviations from that baseline.
2. Audit candidate iSCSI implementations for exact license, Windows build, protocol coverage, and maintenance.
3. Decide the RustDisk project license before accepting outside contributions or distributing binaries.
4. Run the physical boot experiment with a disposable target using the selected reference test profile.
5. Update ADRs and compatibility matrix with actual evidence.
