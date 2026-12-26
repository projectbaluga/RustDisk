# RustDisk Phase 0 Readiness and Open Decisions

Version 0.5 | Snapshot: 2026-12-26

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
| Image access and durability | Positional raw-image reader, journaled writes, committed transaction replay, cross-process journal lock | Implemented prototype; Windows and Ubuntu CI passed |
| Per-client storage | Persistent/disposable COW overlays and one-transaction multi-block writes | Implemented prototype; recovery and isolation tests pass in CI |
| iSCSI/SCSI | Protocol specification and initial loopback implementation | Initial SCSI subset, segmented reads, negotiated R2T/Data-Out writes, CHAP-MD5 one-way/mutual E2E loopback tests; protected credentials/ACL and full interoperability remain unproven |
| Windows host I/O | Windows I/O design | Draft committed |
| Boot feasibility | Physical Windows boot PoC plan | Draft committed |
| Dependency risk | Dependency/license audit | Initial candidate review |
| OS/hardware scope | Compatibility matrix | Proposed matrix |
| Hardware planning | RustDisk hardware sizing | Initial lab profiles drafted |
| Quality assurance | Test strategy | Draft committed |
| Architecture governance | ADRs | Initial decisions committed |
| Build foundation | Cargo workspace, server CLI, config parser, read-only storage/config preflight | Implemented; Windows and Ubuntu CI passed |
| Rust CI | Windows and Ubuntu checks | Passed |
| Documentation CI | Whitespace and relative-link checks | Passed |

## 3. Current truth

- The shared core validates disk capacity, logical block size, alignment, LBA arithmetic, range bounds, and byte offsets.
- The image crate has bounded positional raw-image reads, journal-backed writes, CRC-32C transaction records, full prevalidation before replay, per-transaction sync barriers, exclusive cross-process journal ownership, and recovery of committed writes.
- The COW layer provides immutable base fallback, per-client overlays, persistent/disposable modes, atomic multi-block transactions, cross-client isolation, and poison-on-uncertain-write behavior until reopen/recovery.
- The server executable is no longer a scaffold: it includes image inspection/creation, serve-loopback, serve-loopback-config, strict client/config parsing, and read-only validate-config preflight.
- The SCSI target supports TEST UNIT READY, INQUIRY, REQUEST SENSE, READ CAPACITY(10/16), READ/WRITE(10/16), and SYNCHRONIZE CACHE(10/16), with a 16 MiB command transfer limit.
- The loopback-only iSCSI service supports the initial SCSI subset, segmented Data-In, immediate data, solicited R2T/Data-Out writes with negotiated burst limits and strict sequence/offset/reserved-field checks, plus bounded zero-length Data-Out PDUs. A separate CHAP-MD5 TCP entry point supports one-way and mutual authentication using in-memory credentials and passes post-login SCSI inquiry tests.
- The normal CLI AuthMethod=None mode and the separate CHAP test entry point are both restricted to IPv4 loopback. CHAP is not wired to the CLI or a protected OS credential store yet. Digest handling, task management, full session recovery, target/LUN ACL, LAN authorization, and multi-connection/multiple-outstanding-command support are not implemented.
- The configured service routes InitiatorName values to separate persistent/disposable COW targets and allows up to 32 concurrent loopback sessions. This is a software limit, not a capacity or performance claim.
- DHCP/ProxyDHCP, TFTP/iPXE orchestration, the Windows service lifecycle, management API/dashboard, journal checkpoint/retirement, comprehensive storage fault injection, and production Windows host I/O qualification remain unimplemented or incomplete.
- No physical Windows 11 remote-disk boot has been demonstrated. Firmware/iBFT/SAN handoff, Windows continuation, and NIC driver compatibility remain critical unknowns.
- No end-to-end performance benchmark or production power-loss qualification has been completed.
- The RustDisk project license is not selected; third-party and boot-artifact distribution review remains open.
- GitHub CI validates only the checked-in code and automated test profile. It does not prove physical boot, general iSCSI interoperability, LAN security, or production durability.

## 4. Critical decisions still open

| Decision | Current position | Evidence required |
|---|---|---|
| Windows 11 network boot path | iPXE SAN/iBFT is an experiment, not a guarantee | Physical end-to-end boot on selected Windows build/NIC |
| iSCSI target profile | Initial SCSI and R2T/Data-Out profile plus CHAP-MD5 loopback E2E test | Protected credential provider, target ACL, digest, task/session recovery, independent initiator and physical Windows tests |
| SCSI command profile | Candidate baseline documented | Capture actual commands from initiators/boot tests |
| Windows host I/O mode | No mode selected | Buffered/overlapped/unbuffered benchmark and recovery tests |
| Overlay/journal durability | Transaction journal and COW recovery implemented as a prototype | Journal checkpoint/retirement, exhaustive crash injection, Windows host flush/power-loss proof |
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
- [ ] CHAP is integrated with a protected OS credential provider, target/LUN ACLs, and the standard server configuration/CLI.
- [ ] The initial RustDisk iSCSI target profile passes an independent initiator interoperability test, including digests and recovery.
- [ ] First physical server/client/NIC inventory recorded against the RustDisk test profile.
- [ ] Physical Windows boot PoC produces a GO, CONDITIONAL GO, or NO-GO report.

Phase 0 is **partially complete**, not closed. Continue risk-managed subsystem prototypes, but do not make production-readiness or Windows network-boot claims until the remaining feasibility, licensing, hardware, and physical-boot gates are closed.

## 6. CI evidence

- Rust checks: https://github.com/projectbaluga/RustDisk/actions/runs/51914337419
- Documentation checks: https://github.com/projectbaluga/RustDisk/actions/runs/51914337445

These passing runs include formatting, workspace tests, and Clippy on Windows and Ubuntu, plus documentation whitespace/link validation. They validate the automated prototype test suite only; they do not validate physical Windows boot, general iSCSI interoperability, LAN deployment, or production power-loss durability.

## 7. Immediate next actions

1. Integrate the tested CHAP login path with a protected Windows credential provider, standard server configuration, initiator/target authorization, and negative access-control tests; keep all modes loopback-only.
2. Implement and verify negotiated header/data CRC-32C digests, then add bounded session timeouts, task management, and reconnect/recovery behavior.
3. Build DHCP/ProxyDHCP, TFTP, and per-client iPXE profiles on an isolated interface without disrupting an existing DHCP service.
4. Validate the target with an independent iSCSI initiator, then run the physical Windows 11 boot PoC against named firmware, Windows build, and NIC combinations.
5. Complete journal checkpoint/retirement, crash/fault injection, and Windows host flush/power-loss qualification.
6. Implement Windows service lifecycle, local management API, and dashboard after the network and privilege boundaries are defined.
7. Approve the RustDisk license and third-party artifact distribution model before packaging binaries.
