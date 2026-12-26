# CCBoot Competitive Analysis

Version 1.0 | Initial public-documentation inventory; recheck against the exact CCBoot edition/version used for each formal comparison.

Primary reference: https://www.ccboot.com/wikis.htm

## Purpose and rules
CCBoot is the principal competitive reference. This document identifies expected workflows and opportunities for independent improvement. It does not claim every listed feature is available in every edition or has been physically tested.

For each category record user problem, documented/observed CCBoot behavior, RustDisk behavior, correctness criteria, performance measures, limitations, evidence, version, and test date.

Do not copy proprietary source, undocumented formats, or protected implementation. Use open standards and appropriately licensed components.

## Capability inventory

| Area | CCBoot capability to investigate | RustDisk objective | Status |
|---|---|---|---|
| Network boot | PXE, DHCP settings, boot delivery | Safe DHCP/ProxyDHCP and stage diagnostics | Planned |
| iSCSI | Network virtual system disk | Correct target, SCSI semantics, session resilience | Planned |
| Images | Shared images and assignments | Immutable versions and atomic promotion | Planned |
| Write-back | Client writable data | Isolated COW with durability policy | Planned |
| Cache | Client/server RAM and disk cache | Bounded, observable, coherent cache | Planned |
| Clients | Inventory and configuration | Stable IDs, profiles, groups, audit | Planned |
| Game disk | Shared game storage | Read-only shared disk and update invalidation | Later |
| Super Client | Image maintenance | Branch-based maintenance and validated promotion | Planned |
| Restore points | Image rollback | Immutable snapshots and tested recovery | Planned |
| Hybrid | Local storage with central management | Optional local SSD deployment | Later |
| Hardware compatibility | NIC/GPU/PnP workflows | Explicit profiles and evidence | Later |
| Multi-NIC | Network traffic distribution | Measured traffic/queue strategy | Later |
| Multi-server | Load balancing/redundancy | Replication with ownership/fencing | Later |
| Monitoring | Server/client status | Boot-stage and per-client I/O visibility | Planned |
| Administration | Management console | Local-first UI, API, automation, diagnostics | Planned |

## Differentiation hypotheses

### Storage correctness and recovery
Opportunity: explicit durability contract, transactional overlay metadata, crash-consistency testing, verified restore, per-client isolation proofs.  
Evidence: fault-injection suite, recovery reports, base-image hash checks, persistent overlay replay.

### Performance visibility
Opportunity: per-client/image IOPS and latency, p50/p95/p99, cache telemetry, boot-stage timing, queue/resource saturation.  
Evidence: benchmark harness, time-series metrics, same-workload CCBoot comparison.

### Easier operation
Opportunity: boot-stage explanations, safe DHCP setup, sanitized diagnostics, API/automation, transactional image promotion/rollback.  
Evidence: operator task tests, fault-resolution time, setup/recovery walkthroughs.

### Transparent compatibility
Opportunity: published hardware/NIC/firmware/OS matrix and clear unsupported combinations.  
Evidence: physical hardware inventory, firmware/driver versions and repeated boot tests.

## Fair benchmark method
Equalize server/client hardware, firmware, RAM, OS build/image, storage device/filesystem, NICs, switch/cabling/link/VLAN/MTU, cache state, client count, workload, queue depth, duration and background processes. Repeat runs and report median/tail behavior; do not publish a best single run.

Measure PXE-to-bootloader and Windows boot time; cold/warm boot; random/sequential throughput; IOPS; p50/p95/p99 latency; boot-storm distribution; CPU/RAM per client; network retransmits/loss; cache hit ratio; write-back allocation; recovery time and correctness.

## Scorecard
Score 1–5 only with evidence: functionality/compatibility, boot reliability, storage integrity/recovery, workload performance, scalability, security, administration/diagnostics, maintenance/upgrade. “Not tested” is valid. Every score links to a dated report.

## Research backlog
Re-verify CCBoot requirements and feature pages for exact edition/version. Record actual settings. Document public cache/write-back workflows. Build equivalent Windows workloads. Compare boot storms at 5/25/50/100 clients when lab hardware permits. Record limitations.

## Host OS clarification
RustDisk's primary host target is Windows 11 Pro. “Server” describes the computer's role; it does not inherently mean Windows Server edition. RustDisk compatibility and client capacity must be validated against its own architecture, OS constraints, hardware and tests—not inferred from CCBoot SMB-specific limits.
