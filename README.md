# RustDisk

**Next-generation diskless infrastructure, engineered in Rust.**

RustDisk is an independent project to build a reliable, high-performance diskless computing platform for labs, gaming centers, schools, and managed PC environments.

The ambition is not to reproduce CCBoot screen-for-screen. The goal is to build a better platform through measurable improvements in storage correctness, boot reliability, I/O performance, observability, security, automation, and ease of operation.

> **Project status: Planning and proof-of-concept stage.** RustDisk is not production-ready. No Windows diskless boot, iSCSI target, virtual disk, or copy-on-write capability should be considered implemented until code and repeatable tests demonstrate it.

## Product goals

- Boot supported client PCs from centrally managed network images.
- Keep shared base images protected from normal client writes.
- Give each client an isolated writable layer with explicit persistence/reset policy.
- Recover safely from service, host, network, and power failures.
- Make performance measurable with reproducible benchmarks.
- Operate locally without requiring a cloud account or internet connection.
- Provide a clear management API, diagnostics, and administration experience.
- Support ordinary Windows desktop hosts as a first-class deployment goal, subject to compatibility testing.

## Target platforms

| Role | Initial target | Notes |
|---|---|---|
| RustDisk server host | Windows 11 Pro x64 | Primary development and validation target; host-specific behavior must be tested. |
| Additional server hosts | Windows Server 2022/2025 | Optional compatibility target, not a requirement. |
| Legacy server host | Windows 10 Pro x64 | Compatibility target only; account for Microsoft's end-of-support and ESU lifecycle. |
| Diskless client | Windows 11 x64 | Primary client target; actual boot-chain and NIC compatibility are critical proof-of-concept gates. |
| Legacy diskless client | Windows 10 x64 | Secondary compatibility target. |
| Future server host | Linux x86_64 | Long-term option; not part of the first MVP. |

The server OS is not the same thing as the client OS. “Server” describes RustDisk's role. RustDisk must not require Windows Server merely because it provides network services.

## First engineering milestone

Prove the complete boot path on physical hardware:

1. A client obtains the intended PXE/iPXE configuration.
2. The boot environment discovers and logs in to a RustDisk iSCSI target.
3. The boot firmware/loader hands off the required iSCSI boot information correctly.
4. Windows Setup/boot components and the selected NIC driver can continue the boot from the remote disk.
5. The client can read and write a test disk without corrupting the backing image.

A successful iPXE SAN login alone is **not** proof that Windows can complete an iSCSI boot. This must be demonstrated on the target hardware and Windows build.

## Architecture principles

1. **Correctness before speed.** Data integrity and durability take priority over benchmark numbers.
2. **Immutable shared base.** Normal clients never write to a shared base image.
3. **Per-client isolation.** Client write layers must be independent.
4. **Explicit durability.** Flush, ordering, acknowledgement, and recovery semantics must be documented and tested.
5. **No hidden dependencies.** The critical data path must not depend on SMB sharing or a Windows Server-only role.
6. **Management is off the data path.** Dashboard/database operations must not block storage I/O.
7. **Fail safely.** Ambiguous state, failed recovery, or exhausted write-back storage must not silently corrupt images.
8. **Evidence-led performance.** Compare against CCBoot using identical hardware, images, client workloads, and network conditions.
9. **Small, reviewable changes.** Use tests, benchmarks, and Architecture Decision Records (ADRs).

## Repository map

- `ROADMAP.md` — phased product and engineering roadmap.
- `docs/PRD.md` — product requirements and MVP scope.
- `docs/SRS.md` — testable software requirements.
- `docs/ARCHITECTURE.md` — proposed high-level system architecture.
- `docs/COMPETITIVE-ANALYSIS.md` — CCBoot capability inventory and differentiation plan.
- `docs/STORAGE-DESIGN.md` — virtual disk, copy-on-write, journaling, and recovery design.
- `docs/NETWORK-BOOT-DESIGN.md` — DHCP/PXE/iPXE/TFTP/iSCSI boot investigation.
- `docs/SECURITY.md` — threat model and security baseline.
- `docs/adr/` — decisions that materially affect the architecture.
- `CONTRIBUTING.md` — contribution and engineering workflow.

## Development status

| Capability | Status |
|---|---|
| Product vision and initial roadmap | Documented |
| Requirements and architecture baseline | Initial draft |
| Rust workspace and application code | Not started |
| PXE/DHCP/TFTP services | Not implemented |
| iSCSI target | Not implemented |
| Virtual block storage | Not implemented |
| Copy-on-write/write-back | Not implemented |
| Windows diskless boot | Not proven |
| Dashboard/API | Not implemented |
| Performance and recovery benchmarks | Not established |

## Documentation and references

- CCBoot documentation index: <https://www.ccboot.com/wikis.htm>
- iPXE SAN boot documentation: <https://ipxe.org/sanboot>
- iSCSI protocol specification, RFC 7143: <https://www.rfc-editor.org/rfc/rfc7143>
- Rust: <https://www.rust-lang.org/>
- Tokio: <https://tokio.rs/>

CCBoot is a competitive reference, not a source of proprietary code or undocumented formats. RustDisk will use documented behavior, open standards, and independently designed implementations. Any third-party software or boot component must receive a license and notice review before distribution.

## License

No project license has been selected yet. Until a license is approved and added, all rights are reserved by default. Do not assume that the public repository grants permission to reuse, redistribute, or commercially exploit RustDisk code.
