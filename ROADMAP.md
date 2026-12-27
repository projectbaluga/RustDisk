# RustDisk Master Roadmap

Version 1.5 | Engineering baseline | 2026-12-26

## Product north star

Build a reliable, high-performance network-boot and virtual-disk platform with measurable results for storage integrity, boot reliability, performance, security, scalability, and operability.

End-to-end success means a supported physical client obtains PXE configuration, connects to a RustDisk remote disk, completes Windows boot, and performs isolated writes through a recoverable per-client overlay without changing the shared base image.

**Critical warning:** an iPXE SAN login alone does not prove Windows can complete an iSCSI boot. Windows boot continuation, iBFT/SAN handoff, NIC driver availability, firmware behavior, and recovery must be physically demonstrated.

## Current baseline

- Product requirements, SRS, architecture, security baseline, test strategy, compatibility matrix, hardware sizing, and physical Windows boot experiment criteria are documented.
- The shared core crate implements checked block geometry, logical block validation, and LBA-to-byte range conversion.
- The image crate implements bounded positional raw-image reads, journal-backed writes, CRC-32C-protected records, committed transaction validation/replay, cross-process exclusive journal locking, and crash-tail recovery.
- The COW layer provides immutable shared-base reads, per-client writable overlays, persistent/disposable modes, independent client data, one-transaction multi-block writes, and poison-on-uncertain-write behavior until reopen/recovery.
- The server CLI provides help/version, raw-image inspection/creation, strict multi-client config loading, read-only storage/config preflight, and loopback-only single/multi-client serving.
- The client registry maps exact InitiatorName identities to isolated targets and prevents duplicate mutable paths and simultaneous sessions for one client.
- The SCSI subset implements TEST UNIT READY, INQUIRY, REQUEST SENSE, READ CAPACITY(10/16), READ/WRITE(10/16), and SYNCHRONIZE CACHE, with a 16 MiB per-command transfer cap.
- The iSCSI prototype has bounded BHS/AHS/data framing, fragmented/coalesced TCP decoding, segmented Data-In, ImmediateData negotiation, bounded solicited R2T/Data-Out writes, and CHAP-MD5 one-way/optional-mutual login. The configured CLI provisions and loads per-target/per-initiator secrets through the current Windows user's Credential Manager; TCP-to-SCSI CHAP tests cover authentication before target access. The write path validates ITT/TTT, R2TSN, per-R2T DataSN, ExpStatSN, contiguous buffer offsets, negotiated burst lengths, reserved fields, and unsupported AHS.
- All iSCSI listeners remain IPv4 loopback-only. `serve-loopback` remains an unauthenticated development mode; `serve-loopback-config` supports CHAP-MD5 with Windows Credential Manager-backed credentials, including optional mutual authentication. CHAP does not encrypt traffic. Digests, target/LUN ACL enforcement, task management, full session recovery, multiple outstanding commands, and LAN authorization are not implemented.
- The configured loopback service provisions per-initiator targets after login and is bounded to 32 concurrent sessions. Config preflight validates base images, overlay capacities, journal paths, and disposable-overlay state.
- CI has passed on Windows and Ubuntu for formatting, workspace tests, and Clippy; documentation link/whitespace checks also pass for the verified commits.
- A standalone read-only TFTP service is implemented with explicit IPv4 binding, canonical asset-root confinement, symlink escape checks, bounded file/request/worker sizes, and transfer retry limits. A bounded DHCPv4/PXE parser validates BOOTREQUEST headers, DHCP option overload, identity options 60/93/94/97, and encapsulated option-43 boot discovery (multiple server-type groups, optional boot item, and credentials-request detection). A pure PXE Boot Server ACK encoder is implemented and tested; it echoes the transaction/client identity, sets the existing client address in yiaddr, supplies the TFTP next-server and confined boot filename, and rejects credential requests. It has no socket listener and does not allocate leases. The UDP/4011 ProxyDHCP service, per-client boot-profile allowlist, relay support, rate limiting, HTTP/iPXE script orchestration, management API/dashboard, Windows service installation, journal checkpoint/retirement, exhaustive fault injection, performance qualification, and physical Windows remote-boot proof remain outstanding.
- No project-wide license has been selected.

See docs/PHASE-0-READINESS.md for open readiness decisions and docs/HARDWARE-SIZING.md for provisional RustDisk lab profiles. These profiles are planning estimates, not certified requirements or capacity guarantees.

## Non-negotiable principles

1. Correctness and data integrity before speed.
2. Shared base images are immutable for normal clients.
3. Each client has an independent writable layer.
4. Persistent and disposable behavior is explicit and testable.
5. Acknowledged durable writes meet documented flush and ordering guarantees.
6. Management and monitoring must not block the storage data path.
7. Prefer open protocols and independently designed implementation.
8. Local and offline-capable operation; no mandatory cloud dependency.
9. Windows 11 Pro x64 is the primary initial server-host target. Windows Server is optional.
10. Publish performance claims only with reproducible, dated test evidence.

## Release strategy

| Release | Intent | Exit outcome |
|---|---|---|
| Research prototypes | Retire critical unknowns | Physical Windows boot experiment, iSCSI experiment, crash-consistency experiment |
| 0.1 MVP | First usable network-boot workflow | Validated client boot path, protected base, isolated COW overlay, durable write-back, basic client administration |
| 0.5 Beta | Complete core operations | Image lifecycle, cache, metrics, recovery tools, broader hardware validation |
| 0.9 RC | Production qualification | Security review, stress/fault tests, installer/upgrade/restore qualification |
| 1.0 Production | Supported stable product | Compatibility matrix, recovery evidence, benchmark report, support process |

Versions are quality gates, not calendar promises.

## Phase 0 — Product discovery and requirements

Define target users, deployment topologies, client profiles, host/client OS matrix, PRD, SRS, architecture, threat model, test strategy, risk register, dependency/license audit, and benchmark method. Separate verified facts, assumptions, unknowns, and proposed behavior.

Deliverables: PRD, SRS, requirements coverage matrix, architecture baseline, ADRs, risk register, test plan.

**Current status:** Initial documentation baseline is committed. Remaining Phase 0 work includes dependency selection, project license decision, hardware inventory, and Windows iSCSI boot feasibility. Scaffold CI is validated, but it does not close the boot or storage feasibility gates.

Exit: every P0 requirement has a verification method; critical unknowns have experiments and go/no-go criteria.

## Phase 1 — Engineering foundation

Create Rust workspace and module boundaries; formatting/lint/test/CI; config validation; structured logs; diagnostics; error taxonomy; Windows service install/start/stop; privilege/ACL/firewall design; graceful shutdown. Start as a modular monolith, not microservices.

**Current status:** The shared core, raw-image reader, journal-backed image writer, committed transaction replay, cross-process locking, COW overlay, CLI, strict multi-client configuration, config preflight, initial SCSI processor, and loopback-only iSCSI TCP service are implemented. The configured service supports Windows Credential Manager-backed CHAP, but the complete service is still a loopback prototype, not a production Windows service. Journal checkpoint/retirement, comprehensive fault injection, Windows service lifecycle/ACLs, structured observability, and platform power-loss qualification remain open.

Exit: clean build/tests; service installs, starts, reports health, shuts down safely, and rejects invalid config.

## Phase 2 — PXE and network boot

Capture DHCP/PXE behavior on isolated LAN. The bounded DHCPv4/PXE request parser supports option-overload and encapsulated option-43 PXE discovery, including boot-server groups and the default type-0/layer-0 boot item. A pure PXE Boot Server ACK encoder is implemented with no lease allocation or socket side effects. The next step is a per-client allowlisted UDP/4011 ProxyDHCP listener; it must not compete with the existing DHCP server. The first read-only TFTP asset service is implemented: it binds to an explicit local IPv4 address, confines paths to a canonical asset directory, rejects uploads, and applies request/file/worker/retry limits. Next implement and validate ProxyDHCP-first option delivery without competing to lease addresses. Add PXE option selection and HTTP/iPXE script delivery only after packet-level tests and isolated network validation. Built-in DHCP remains restricted to a separately approved lab-only design. Serve first-stage iPXE by TFTP; evaluate HTTP for later assets. Generate per-client profiles. Validate UEFI x64 first; legacy BIOS later if required. Treat Secure Boot/signing as separate work.

Exit: physical clients obtain correct boot files/config without disrupting existing DHCP.

## Phase 3 — iSCSI and Windows boot proof of concept

Highest-risk gate. Evaluate target implementations for protocol coverage, Windows support, code quality, maintenance, security, and license. Test discovery/login, read/write, flush, task management, reconnect, and authentication. Validate iPXE SAN and iBFT on exact Windows build and physical NICs. Test at least two NIC/motherboard families. Stop and reassess if Windows boot continuation is not viable.

Deliverable: protocol test report, physical Windows boot proof, hardware/driver notes, MVP go/no-go decision.

**Current status:** A restricted loopback iSCSI target now handles CHAP-MD5 login (one-way and optional mutual), the initial SCSI subset, segmented reads, and immediate plus solicited R2T/Data-Out writes. Header/data digests, task management, full session recovery, target/LUN ACL enforcement, LAN authorization, and physical Windows boot continuation have not been validated.

Exit: a physical Windows client completes the entire remote-disk boot and repeatable read/write/reboot tests.

## Phase 4 — Virtual block and image foundation

Start with raw image backing. Build validated geometry and bounded read-only block operations first; the initial reader is now implemented. Define capacity, logical sector size, alignment, bounds, discard. Separate block abstraction from Windows file I/O. Validate buffered/unbuffered and overlapped I/O, flush and sharing semantics. Add immutable image IDs/versions and validation.

Exit: reference read/write tests pass; bounds, alignment, flush, shutdown, and base protection pass.

## Phase 5 — COW, write-back, and recovery

Build per-client overlay and read resolution; transactional writes, journal, checksums, explicit flush semantics; persistent/disposable policies; reset, retention, quota, backup/export; full volume, short writes, flush failure, corruption, interrupted shutdown tests. Batching only if durability remains unchanged.

**Current status:** The raw-image journal and per-client COW implementation support persistent/disposable overlays, multi-block journal transactions, exclusive ownership, recovery replay, and uncertainty poisoning. Exhaustive fault injection and Windows host power-loss qualification are still required.

Exit: multiple clients share one immutable base with isolated writes; policies behave exactly; no acknowledged durable write lost in tested failure model.

## Phase 6 — Client registry and operations

Register clients by stable ID and approved MACs; assign image/target/boot profile/overlay policy; track boot stages, sessions and metrics; safe disconnect/reset/restart; audit destructive actions.

**Current status:** A strict local configuration file and read-only `validate-config` preflight are implemented, and the client registry routes exact initiator identities to isolated targets. There is no operator-facing API or dashboard yet.

Exit: operators provision and manage clients without editing internal files.

## Phase 7 — Performance and cache

Establish uncached baseline. Add bounded server RAM read cache. Evaluate persistent NVMe cache only after invalidation/recovery rules. Optimize coalescing/scheduling/batching only from profiling. Cache keys include image version and overlay generation. Client RAM cache is a separate future integration.

Exit: repeatable improvement against the recorded RustDisk baseline without data-integrity regression or unacceptable tail latency.

## Phase 8 — Management API and dashboard

Build local-first dashboard and versioned API; authentication/RBAC/audit; clients/images/targets/storage/cache/services/logs/alerts/metrics; async telemetry; sanitized diagnostics.

Exit: routine operations available via UI/API; privileged actions authorized and audited.

## Phase 9 — Image lifecycle

Add immutable versions, clone, snapshot, restore, branch-based maintenance, candidate validation, atomic promotion/rollback, active-session pinning, backup verification.

Exit: image updates can be validated/promoted/rolled back without changing active sessions unexpectedly.

## Phase 10 — Advanced capabilities and differentiation

Candidate features: shared game disks, personal disks, client-local write-back, Hybrid SSD deployment, hardware profiles, NIC/GPU compatibility workflows, multi-NIC, storage pools, client agent, domain integration, automation SDK. Each feature needs requirements, security review, and acceptance tests.

## Phase 11 — Scale, replication, and HA

Profile 10/25/50/100+ client workloads. Add bounded queues/resource limits/fair scheduling. Design replication and define ownership/fencing/split-brain prevention before failover. Test NIC/disk/process/host failures. Linux host support only after Windows core stabilizes.

Exit: deterministic failure behavior; no dual-writer overlay corruption.

## Phase 12 — Production hardening

Security and license review; signed releases; installer/upgrade/rollback/uninstall; ACL/firewall; backup/restore; soak/stress/fuzz/fault/compatibility/regression; publish support matrix, benchmark method, admin and troubleshooting guides.

Exit: P0 requirements verified; no unresolved critical/high data-loss or remote-compromise issue; recovery, upgrade, restore drills pass.

## Cross-phase quality gates

Correctness, durability, security, performance, observability, compatibility, documentation, and licensing must be addressed in each phase.

## Benchmark methodology

Use fixed server/client hardware, firmware, OS image, NICs, switch, network, workload, cache state, and run duration. Repeat runs; report median and tail behavior. Measure PXE-to-bootloader, Windows boot, boot storms, random/sequential throughput, IOPS, p50/p95/p99 latency, CPU/RAM/client, network retransmits, cache hit ratio, write-back use, recovery time, and data correctness. Publish the exact test setup and raw results; do not make claims without reproducible evidence.

## Critical risks

| Risk | Earliest experiment |
|---|---|
| Windows iSCSI continuation | Physical UEFI client, exact Windows build, iBFT and NIC driver |
| Host flush semantics | Windows file-I/O prototype and crash injection |
| COW recovery | Fault at every transaction boundary |
| DHCP conflicts | Isolated VLAN and ProxyDHCP-first |
| Hardware support | At least two NIC/motherboard families |
| Cache coherence | Versioned keys and invalidation tests |
| Licensing | Audit dependencies and bundled boot artifacts |

## Immediate order

1. Finish the iSCSI security gate: integrate the CHAP loopback login state machine with a protected Windows credential provider, add initiator/target ACL enforcement and negative access-control tests, and keep all service modes loopback-only until the full gate passes.
2. Implement and test negotiated header/data digest handling (CRC-32C), then add bounded task/session lifecycle, timeout, abort, and reconnect behavior.
3. Build DHCP/ProxyDHCP, TFTP, and per-client iPXE configuration on an isolated lab interface; do not start DHCP on all interfaces by default.
4. Run the physical Windows boot PoC against exact firmware, Windows build, and NIC combinations; record a GO/CONDITIONAL GO/NO-GO report. An iPXE SAN login alone is insufficient.
5. Add journal checkpoint/retirement, exhaustive transaction fault injection, and Windows host flush/power-loss qualification before making production durability claims.
6. Build the Windows service lifecycle, local management API, and operator dashboard after service and network security boundaries are defined.
7. Confirm the project license and third-party distribution model before packaging or redistribution.
