# RustDisk Dependency and License Audit

Version 0.1 | Initial research snapshot: 2026-12-26 | No third-party dependency is approved for production.

## 1. Policy

RustDisk has not selected a repository-wide project license. Do not add a LICENSE file or distribute binaries until the project owner approves the license and the third-party distribution model is reviewed.

Every dependency and bundled artifact must be recorded with exact version/commit, source, license expression, transitive dependencies, target-platform support, maintenance signals, known vulnerabilities, and intended use.

Do not select a crate because it is written in Rust or because its README says “high performance”. Review the actual code, tests, platform-specific code, protocol coverage, release history, license, and support obligations.

## 2. Candidate review

| Candidate | Publicly visible information | Possible use | Status / unresolved checks |
|---|---|---|---|
| iPXE | Network boot firmware; SAN/iSCSI and HTTP boot features. Majority GPLv2-or-later with portions under compatible licenses. Its build can generate a per-target license report. | External boot component for PXE/iSCSI PoC | Integration candidate only. Must inspect exact build target license output, source obligations, signing, reproducibility, Windows client compatibility, and distribution model. |
| iscsi-target crate 1.0.0 | docs.rs describes a pure-Rust target with target/session/PDU/auth/SCSI modules and a ScsiBlockDevice trait. | Rapid protocol prototype and code review reference | Not approved. Verify crate owner/source repository, exact package license, full command/negotiation coverage, tests, Windows compilation, dependencies, and maintenance. Example is not proof of production readiness. |
| gostor/rust-scsi | Public repository describes iSCSI and NVMe-oF targets, SCSI router, multiple backends, and cluster options; README lists Linux-specific network optimizations. | Compare architecture and command coverage; possible component evaluation | Not approved. Verify repository state, license in source tree, Windows target support, dependency graph, tested protocol profile, and build on Windows. Do not assume Linux optimizations work on Windows. |
| SnowSCSI / snowscsi 0.2.0 | docs.rs lists MIT OR Apache-2.0, Rust 1.87+, embedded-first no_std SCSI/device-emulation core with an iSCSI transport. | SCSI command-layer research and portability reference | Not approved as network target. Verify actual transport scope, Windows server usability, supported SCSI commands, tests, and current upstream activity. Its embedded-first design may not fit a Windows TCP target directly. |
| Tokio | Async Rust runtime candidate | Network services and task scheduling | Not selected until Windows I/O behavior and workload profile are tested. Check package license, MSRV, features, and runtime overhead. |
| Axum | HTTP framework candidate | Management API | Not selected. Check license, MSRV, dependency graph, and security maintenance. |
| Serde | Serialization framework candidate | Config/API types | Not selected. Check license and format/versioning policy. |
| tracing | Structured diagnostics candidate | Logs and spans | Not selected. Define redaction and retention first. |
| windows / windows-sys | Rust Windows API bindings candidate | CreateFileW, overlapped I/O, service APIs, FlushFileBuffers | Not selected. Compare generated API coverage, feature flags, unsafe boundaries, license, and MSRV. |
| SQLite binding | Control-plane metadata candidate | Client/image/config metadata only | Not selected. Database must not sit in the block I/O hot path. Check wrapper license, threading model, backup behavior, and migration tooling. |

Research references:
- iPXE licensing: https://www.ipxe.org/licensing
- iPXE SAN boot: https://ipxe.org/cmd/sanboot
- iscsi-target docs: https://docs.rs/iscsi-target/latest/iscsi_target/
- gostor/rust-scsi: https://github.com/gostor/rust-scsi
- SnowSCSI crate: https://docs.rs/crate/snowscsi/0.2.0

## 3. iPXE distribution decision

The iPXE project says most code is GPL version 2 or later, while some files use GPL-compatible licenses. It documents a per-build license report using a .licence build target.

Before shipping a particular EFI/ROM binary:
1. Pin an iPXE commit.
2. Record build configuration and enabled drivers/features.
3. Run the documented license-report target for the exact output artifact.
4. Archive the report with the release.
5. Review source/notices/relinking obligations and how RustDisk distributes the artifact.
6. Establish a security-update and rebuild process.
7. Verify Secure Boot and signing requirements independently.

Do not assume every iPXE binary has the same effective license. Do not remove iPXE attribution or licensing notices.

## 4. License policy options

The RustDisk project license is an owner decision. Common permissive options may be evaluated, including MIT or Apache-2.0 or a dual license. Evaluate patent, notice, contributor, and commercial distribution requirements before choosing.

No license is selected by this document. Until a license is added, repository visitors should not assume permission to reuse or distribute RustDisk code.

## 5. Required audit artifacts

Before dependency approval, maintain:
- Direct dependency list with exact versions
- Cargo.lock committed for application builds
- License inventory (including transitive dependencies)
- Source/repository links and upstream commit
- Windows build/test evidence
- Security advisory scan
- Known limitations and alternatives considered
- iPXE per-artifact license report if bundled
- Third-party notices and source-offer obligations where applicable

## 6. Approval gates

A dependency is approved only when:
1. License is compatible with the selected RustDisk distribution license.
2. Required notices/source obligations can be met.
3. It builds on the supported Windows host target.
4. Its protocol/API surface meets the requirement.
5. Tests and maintenance status are acceptable.
6. It has no unresolved critical vulnerability.
7. The decision is recorded in an ADR if it affects a critical subsystem.

## 7. First implementation policy

The initial Cargo workspace will have no external runtime dependencies. This provides a reproducible scaffold while protocol/storage candidates are evaluated separately. Add dependencies only with documented justification and audit.
