# RustDisk

**Next-generation diskless infrastructure, engineered in Rust.**

RustDisk is an independent project to build a reliable, high-performance diskless computing platform for gaming centers, schools, laboratories, and managed PC environments.

RustDisk is being designed around its own requirements, architecture, and measurable acceptance criteria for storage integrity, boot reliability, I/O performance, observability, security, automation, and ease of operation.

> **Project status: Early engineering prototype.** RustDisk is not production-ready. The workspace includes validated block geometry, journal-backed writes, per-client copy-on-write disks, a SCSI command processor, initiator-to-overlay routing, strict multi-client configuration, and a loopback-only iSCSI TCP service. The configured multi-client CLI now supports either unauthenticated development login or CHAP-MD5 authentication backed by the current Windows user's Credential Manager. CHAP supports one-way and optional mutual authentication with OS-generated 128-bit secrets/challenges and constant-time response verification. The service remains loopback-only; CHAP does not encrypt traffic and does not yet provide LAN authorization or target/LUN ACL enforcement. The write path supports bounded immediate data plus solicited R2T/Data-Out transfers. Digests, full iSCSI task/session recovery, a live ProxyDHCP service, PXE client-profile selection, iPXE orchestration, Windows boot continuation, and production crash-consistency guarantees remain incomplete or unproven. A bounded DHCPv4/PXE parser validates BOOTP fields, option overload, PXE identity, and encapsulated option-43 boot discovery. A pure PXE Boot Server ACK encoder builds tested response packets without allocating leases or binding a network socket. A standalone read-only TFTP service serves confined boot assets on an explicitly selected IPv4 address.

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
| Primary client | Windows 11 x64 | Primary target; full boot chain must be physically proven |
| Legacy client | Windows 10 x64 | Secondary compatibility target |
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
| Checked block geometry and LBA range conversion | Implemented in core; Windows and Ubuntu CI passed |
| Read-only raw-image reader | Implemented in rustdisk-image; Windows and Ubuntu CI passed |
| Committed transaction replay | Implemented with exclusive image locking, full-range prevalidation, positional writes, and per-transaction sync; CI passed |
| iSCSI/SCSI, Windows host I/O and boot PoC specifications | Drafted |
| Dependency/license audit and compatibility matrix | Drafted |
| Minimal Rust workspace | Created |
| Server CLI help/version, raw-image inspection, and aligned image creation | Implemented; Windows and Ubuntu CI passed |
| Scaffold CI (Windows and Ubuntu) | Passed |
| Documentation checks | Passed |
| PXE/DHCP/ProxyDHCP orchestration | Not implemented |
| Read-only TFTP boot-asset service | Implemented as a separate explicit-interface service with path confinement, symlink-escape checks, request/file/worker limits, bounded retries, and RRQ/WRQ behavior tests; CI verification pending |
| iSCSI PDU framing | Bounded BHS/AHS/data-segment encoder plus incremental decoder for fragmented/coalesced TCP reads; digests are disabled |
| Restricted iSCSI login negotiation | AuthMethod=None development path plus CHAP-MD5 using Windows Credential Manager; one-way and optional mutual authentication, digest=None, one connection, ERL 0 |
| Loopback iSCSI TCP target | Single-client and configured multi-client modes; CHAP credential provisioning/loading in the CLI, initiator-based target provisioning, 32-session software limit, segmented Data-In and bounded immediate/R2T Data-Out; no LAN exposure |
| Full iSCSI target compliance | Not implemented |
| SCSI command processor | Initial subset implemented: TEST UNIT READY, standard INQUIRY, REQUEST SENSE, READ CAPACITY(10/16), READ/WRITE(10/16), SYNCHRONIZE CACHE(10/16); 16 MiB command transfer cap; Windows and Ubuntu CI passed |
| Journal-backed writable raw-image API | Implemented; Windows and Ubuntu CI passed |
| Per-client copy-on-write overlay | Implemented prototype: immutable base reads, independent overlay+journal, persistent/disposable modes, atomic multi-block journal transactions, and poison-on-uncertain-write recovery; Windows and Ubuntu checks have passed for the storage baseline |
| Windows network boot | Not proven |
| Dashboard/API | Not implemented |
| Production security and performance validation | Not started |

The server executable provides `inspect-image` and `create-image` local image utilities, `serve-loopback` for one preconfigured unauthenticated development session, and `serve-loopback-config` for initiator-based client routing. The configured command loads one server section and one or more client sections, binds strictly to `127.0.0.1`, and handles up to 32 concurrent sessions. It supports either explicit unauthenticated development login or CHAP-MD5 credentials stored in the current Windows user's Credential Manager; validate credentials with `validate-config` before starting. Neither mode may be exposed to a LAN. CHAP authenticates the initiator and can optionally authenticate the target, but does not encrypt data or replace network ACLs. Each client disk uses a separate overlay and journal; reads fall back to the shared base until a block is written, and persistent overlays are reconstructed from validated recovery transactions after reopening. Disposable overlays are removed when the disk handle closes normally. Multi-block COW writes use one journal transaction, and uncertain overlay write outcomes poison that live disk handle until it is reopened and recovered. The TCP prototype supports login, the initial SCSI command subset, segmented Data-In, and bounded writes using immediate data plus solicited R2T/Data-Out bursts. A separate unauthenticated, read-only TFTP service can serve approved boot assets on an explicitly selected IPv4 address; it does not provide DHCP/ProxyDHCP or Windows boot proof. The write receiver validates ITT, TTT, R2TSN, DataSN, ExpStatSN, absolute buffer offsets, final-segment placement, negotiated burst sizes, reserved fields, and unsupported AHS; it also accepts zero-length Data-Out PDUs within a bounded per-burst count. CHAP-MD5 supports one-way and optional mutual authentication and is exercised through loopback TCP tests. Digests, task management, full session recovery, target/LUN ACLs, DHCP/ProxyDHCP, TFTP/iPXE, physical Windows diskless-boot validation, journal checkpoint/retirement, comprehensive fault-injection testing, and production crash-consistency validation remain outstanding.

## Documentation

- [Master roadmap](ROADMAP.md)
- [Phase 0 readiness and open decisions](docs/PHASE-0-READINESS.md)
- [RustDisk hardware sizing](docs/HARDWARE-SIZING.md)
- [Product requirements (PRD)](docs/PRD.md)
- [Software requirements (SRS)](docs/SRS.md)
- [High-level architecture](docs/ARCHITECTURE.md)
- [iSCSI/SCSI implementation specification](docs/ISCSI-SCSI-SPEC.md)
- [Storage and COW design](docs/STORAGE-DESIGN.md)
- [Windows host I/O design](docs/WINDOWS-HOST-IO.md)
- [Network boot design](docs/NETWORK-BOOT-DESIGN.md)
- [DHCPv4, PXE discovery parser, and Boot Server ACK encoder](docs/DHCP-PARSER.md)
- [TFTP boot asset service](docs/TFTP.md)
- [Physical Windows boot PoC plan](docs/BOOT-POC-PLAN.md)
- [Dependency and license audit](docs/DEPENDENCY-LICENSE-AUDIT.md)
- [Compatibility matrix](docs/COMPATIBILITY-MATRIX.md)
- [Security baseline](docs/SECURITY.md)
- [Multi-client server configuration](docs/server-config.md)
- [Test strategy](docs/TEST-STRATEGY.md)
- [Architecture Decision Records](docs/adr/)

## Workspace components

- rustdisk-core — shared domain types and validated block geometry.
- rustdisk-image — raw-image access, journal-backed writes, committed-transaction replay, and per-client copy-on-write overlays.
- rustdisk-server — local image CLI, SCSI command processor, bounded iSCSI framing/login modules, client-to-overlay registry, configuration loader, and loopback-only multi-session TCP service.

## Workspace commands

Build and test with the pinned stable Rust toolchain:

    cargo build --workspace --locked
    cargo test --workspace --all-targets --locked
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets --locked -- -D warnings

Run the server CLI:

    cargo run -p rustdisk-server -- --help
    cargo run -p rustdisk-server -- create-image ./images/lab.img 10737418240 512
    cargo run -p rustdisk-server -- inspect-image ./images/lab.img
    cargo run -p rustdisk-server -- serve-loopback ./images/base.img ./overlays/client0.img ./overlays/client0.journal iqn.2026-01.local.rustdisk:client0 3260 512
    cargo run -p rustdisk-server -- validate-config ./rustdisk-server.conf
    cargo run -p rustdisk-server -- serve-loopback-config ./rustdisk-server.conf

The multi-client config format and a complete settings reference are documented in [server configuration](docs/server-config.md). Image creation uses exclusive file creation and refuses to overwrite an existing path. The requested capacity must be positive and aligned to the selected logical block size. `serve-loopback` accepts one session on IPv4 loopback only and exits after disconnect. Passing CI validates the code and tests included in the prototype; it does not validate LAN deployment, full iSCSI interoperability, PXE/network boot, Windows boot, or power-loss durability.

## Architecture principles

1. Correctness before speed.
2. Immutable base images for normal client sessions.
3. Independent per-client overlays.
4. Explicit durability and recovery semantics.
5. Management stays off the storage hot path.
6. Open standards and independently designed implementation.
7. Evidence-led performance claims.
8. Small, reviewable changes with tests and ADRs.

## Technical references

- iPXE SAN boot: https://ipxe.org/cmd/sanboot
- iPXE licensing: https://www.ipxe.org/licensing
- iSCSI protocol, RFC 7143: https://www.rfc-editor.org/rfc/rfc7143
- Microsoft iSCSI boot component testing: https://learn.microsoft.com/en-us/windows-hardware/test/hlk/testref/iscsi-boot-component-testing-prerequisites
- Microsoft Windows file buffering: https://learn.microsoft.com/en-us/windows/win32/fileio/file-buffering

Third-party software and boot artifacts require a license review before distribution.

## License

No project license has been selected. Until a license is approved and added, all rights are reserved by default. A public repository does not itself grant permission to reuse, redistribute, or commercially exploit RustDisk code.
