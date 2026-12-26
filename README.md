# RustDisk

**Next-generation diskless infrastructure, engineered in Rust.**

RustDisk is an independent project to build a reliable, high-performance diskless computing platform for gaming centers, schools, laboratories, and managed PC environments.

The ambition is not to reproduce CCBoot screen-for-screen. The goal is to build a better platform through measurable improvements in storage correctness, boot reliability, I/O performance, observability, security, automation, and ease of operation.

> **Project status: Planning baseline and minimal Rust scaffold.** RustDisk is not production-ready. Windows diskless boot, an iSCSI target, virtual block storage, copy-on-write overlays, and write-back recovery have not yet been implemented or proven.

## Product goals

- Boot supported client PCs from centrally managed network images.
- Keep shared base images protected from normal client writes.
- Give each client an isolated writable layer with explicit persistence/reset policy.
- Recover safely from service, host, network, and power failures.
- Measure performance with reproducible benchmarks.
- Operate locally without requiring a cloud account or internet connection.
- Provide a management API, diagnostics, and administration experience.
- Support ordinary Windows desktop hosts as a first-class deployment goal, subject to compatibility testing.

## Target platforms

| Role | Initial target | Notes |
|---|---|---|
| RustDisk server host | Windows 11 Pro x64 | Primary development and validation target |
| Optional server hosts | Windows Server 2022/2025 | Additional target, not a requirement |
| Legacy server host | Windows 10 Pro x64 | Compatibility evaluation only; account for OS lifecycle/ESU |
| Diskless client | Windows 11 x64 | Primary target; full boot chain must be physically proven |
| Legacy diskless client | Windows 10 x64 | Secondary compatibility target |
| Future server host | Linux x86_64 | Long-term direction, outside MVP |

“Server” describes the computer's role. It does not inherently require Windows Server edition.

## First engineering milestone

Prove the complete boot path on physical hardware:

1. A client obtains the intended PXE/iPXE configuration.
2. The boot environment discovers and logs in to a RustDisk iSCSI target.
3. The firmware/bootloader hands off the required SAN/iBFT information.
4. Windows boot components and the selected NIC driver continue booting from the remote disk.
5. The client reads and writes a test disk without corrupting the backing image.

An iPXE SAN login alone is not proof that Windows can complete an iSCSI boot. This is the first major go/no-go gate.

## Current implementation status

| Capability | Status |
|---|---|
| Product and engineering roadmap | Documented |
| PRD, SRS and architecture baseline | Documented |
| iSCSI/SCSI, Windows host I/O and boot PoC specifications | Drafted |
| Dependency/license audit and compatibility matrix | Drafted |
| Minimal Rust workspace | Created |
| Scaffold CI (Windows and Ubuntu) | Passed |
| Documentation checks | Passed |
| PXE/DHCP/TFTP services | Not implemented |
| iSCSI target | Not implemented |
| Virtual block storage | Not implemented |
| Copy-on-write/write-back | Not implemented |
| Windows diskless boot | Not proven |
| Dashboard/API | Not implemented |
| Production security and performance validation | Not started |

The current binary is only a scaffold. It explicitly reports that no network or storage services are enabled.

## Documentation

- [Master roadmap](ROADMAP.md)
- [Phase 0 readiness and open decisions](docs/PHASE-0-READINESS.md)
- [Reference hardware profiles based on CCBoot](docs/REFERENCE-HARDWARE-PROFILES.md)
- [Product requirements (PRD)](docs/PRD.md)
- [Software requirements (SRS)](docs/SRS.md)
- [High-level architecture](docs/ARCHITECTURE.md)
- [CCBoot competitive analysis](docs/COMPETITIVE-ANALYSIS.md)
- [iSCSI/SCSI implementation specification](docs/ISCSI-SCSI-SPEC.md)
- [Storage and COW design](docs/STORAGE-DESIGN.md)
- [Windows host I/O design](docs/WINDOWS-HOST-IO.md)
- [Network boot design](docs/NETWORK-BOOT-DESIGN.md)
- [Physical Windows boot PoC plan](docs/BOOT-POC-PLAN.md)
- [Dependency and license audit](docs/DEPENDENCY-LICENSE-AUDIT.md)
- [Compatibility matrix](docs/COMPATIBILITY-MATRIX.md)
- [Security baseline](docs/SECURITY.md)
- [Test strategy](docs/TEST-STRATEGY.md)
- [Architecture Decision Records](docs/adr/)

## Minimal workspace

The repository currently contains two dependency-free crates:

- rustdisk-core — shared product constants and the future domain boundary.
- rustdisk-server — a placeholder executable; no services are started.

Build and test with a stable Rust toolchain:

    cargo build --workspace --locked
    cargo test --workspace --all-targets --locked
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets --locked -- -D warnings

Run the scaffold:

    cargo run -p rustdisk-server

The GitHub Actions workflow has passed on Windows and Ubuntu for the current scaffold. This does not validate PXE, iSCSI, Windows boot, or storage durability.

## Architecture principles

1. Correctness before speed.
2. Immutable base images for normal client sessions.
3. Independent per-client overlays.
4. Explicit durability and recovery semantics.
5. Management stays off the storage hot path.
6. Open standards and independently designed implementation.
7. Evidence-led performance claims.
8. Small, reviewable changes with tests and ADRs.

## References

- CCBoot documentation: https://www.ccboot.com/wikis.htm
- iPXE SAN boot: https://ipxe.org/cmd/sanboot
- iPXE licensing: https://www.ipxe.org/licensing
- iSCSI protocol, RFC 7143: https://www.rfc-editor.org/rfc/rfc7143
- Microsoft iSCSI boot component testing: https://learn.microsoft.com/en-us/windows-hardware/test/hlk/testref/iscsi-boot-component-testing-prerequisites
- Microsoft Windows file buffering: https://learn.microsoft.com/en-us/windows/win32/fileio/file-buffering

CCBoot is a competitive reference, not a source of proprietary code or undocumented formats. Third-party software and boot artifacts require a license review before distribution.

## License

No project license has been selected. Until a license is approved and added, all rights are reserved by default. A public repository does not itself grant permission to reuse, redistribute, or commercially exploit RustDisk code.
