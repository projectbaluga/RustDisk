# RustDisk Master Roadmap

Version 1.4 | Engineering baseline | 2026-12-26

## Product north star

Build a reliable, high-performance network-boot and virtual-disk platform with measurable results for storage integrity, boot reliability, performance, security, scalability, and operability.

End-to-end success means a supported physical client obtains PXE configuration, connects to a RustDisk remote disk, completes Windows boot, and performs isolated writes through a recoverable per-client overlay without changing the shared base image.

**Critical warning:** an iPXE SAN login alone does not prove Windows can complete an iSCSI boot. Windows boot continuation, iBFT/SAN handoff, NIC driver availability, firmware behavior, and recovery must be physically demonstrated.

## Current baseline

- Product and engineering requirements are documented.
- RustDisk's initial hardware planning and lab profiles are captured in docs/HARDWARE-SIZING.md.
- Checked block geometry and LBA-to-byte range conversion are implemented in the shared core crate with unit tests.
- A read-only raw-image reader uses explicit-offset reads and is covered by unit/integration tests.
- A versioned write-ahead journal format now has an encoder/scanner and a file-backed append prototype with CRC-32C validation, serialized in-process writes, sync_data barriers, sequence recovery, and incomplete-tail repair.
- Detailed iSCSI/SCSI, Windows host I/O, physical boot PoC, dependency/license, and compatibility drafts are in docs/.
- The workspace has no external Rust runtime dependencies; the server binary is still a scaffold.
- GitHub Actions checks pass for Windows, Ubuntu, and documentation validation.
- The file-backed journal prototype does not yet implement cross-process locking, image replay, transaction commit/checkpoint/retirement, or platform power-loss qualification. Writable backing-image I/O, iSCSI target, COW, dashboard, and Windows boot code remain unimplemented.
- No project-wide license has been selected.

See docs/PHASE-0-READINESS.md for the current readiness gate and docs/HARDWARE-SIZING.md for provisional RustDisk lab profiles. These profiles are planning estimates, not certified requirements or capacity guarantees.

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

**Current status:** The shared core validates disk capacity, logical block size, LBA range bounds, and LBA-to-byte conversion. The image crate provides a read-only raw-image reader with checked offsets and positional reads. The server executable remains a placeholder. The journal now has a file-backed append prototype: mutex-serialized in-process writes, sync_data before successful return, sequence recovery, and incomplete-tail repair. It is not yet a complete image durability mechanism: cross-process exclusion, transaction commit/checkpoint, replay idempotence, and platform fault qualification remain open. Do not expose writable-image operations yet.

Exit: clean build/tests; service installs, starts, reports health, shuts down safely, and rejects invalid config.

## Phase 2 — PXE and network boot

Capture DHCP/PXE behavior on isolated LAN. Implement/integrate explicit DHCP-server and ProxyDHCP modes. Serve first-stage iPXE by TFTP; evaluate HTTP for later assets. Generate per-client profiles. Validate UEFI x64 first; legacy BIOS later if required. Treat Secure Boot/signing as separate work.

Exit: physical clients obtain correct boot files/config without disrupting existing DHCP.

## Phase 3 — iSCSI and Windows boot proof of concept

Highest-risk gate. Evaluate target implementations for protocol coverage, Windows support, code quality, maintenance, security, and license. Test discovery/login, read/write, flush, task management, reconnect, and authentication. Validate iPXE SAN and iBFT on exact Windows build and physical NICs. Test at least two NIC/motherboard families. Stop and reassess if Windows boot continuation is not viable.

Deliverable: protocol test report, physical Windows boot proof, hardware/driver notes, MVP go/no-go decision.

Exit: a physical Windows client completes the entire remote-disk boot and repeatable read/write/reboot tests.

## Phase 4 — Virtual block and image foundation

Start with raw image backing. Build validated geometry and bounded read-only block operations first; the initial reader is now implemented. Define capacity, logical sector size, alignment, bounds, discard. Separate block abstraction from Windows file I/O. Validate buffered/unbuffered and overlapped I/O, flush and sharing semantics. Add immutable image IDs/versions and validation.

Exit: reference read/write tests pass; bounds, alignment, flush, shutdown, and base protection pass.

## Phase 5 — COW, write-back, and recovery

Build per-client overlay and read resolution; transactional writes, journal, checksums, explicit flush semantics; persistent/disposable policies; reset, retention, quota, backup/export; full volume, short writes, flush failure, corruption, interrupted shutdown tests. Batching only if durability remains unchanged.

Exit: multiple clients share one immutable base with isolated writes; policies behave exactly; no acknowledged durable write lost in tested failure model.

## Phase 6 — Client registry and operations

Register clients by stable ID and approved MACs; assign image/target/boot profile/overlay policy; track boot stages, sessions and metrics; safe disconnect/reset/restart; audit destructive actions.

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

1. Use the RustDisk hardware planning profiles as the initial lab baseline and document any deviation in each test report.
2. Audit candidate iSCSI implementations against the detailed protocol matrix and Windows build.
3. Confirm the project license and third-party distribution model.
4. Run the physical Windows boot PoC using the initial test profile and record a GO/CONDITIONAL GO/NO-GO report.
5. Add cross-process ownership/locking, then define commit/checkpoint and idempotent image replay; fault-test every transaction boundary before exposing writable-image operations.
