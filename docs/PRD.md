# RustDisk Product Requirements Document

Version 1.0 | Initial baseline for review

## Summary
RustDisk is a local-first diskless computing platform. It centralizes boot images and virtual disks, boots supported clients over a LAN, and isolates client writes from shared base images. The aim is not a screen-for-screen CCBoot clone; it is a measurable improvement in storage correctness, performance, recovery, observability, security, automation, and ease of operation.

## Problem
Organizations with fleets of similar PCs need standardized environments, central updates, reduced local-disk maintenance, and fast recovery. Diskless systems must handle boot storms, network/driver compatibility, storage latency, write isolation, and safe image maintenance.

## Target users
Primary: gaming centers, internet cafés, schools/labs, managed PC rooms, small/medium fleets.  
Secondary: IT administrators, system integrators, MSPs, larger environments.

## Roles

| Role | Needs |
|---|---|
| Owner | Capacity, uptime, backup, cost and license visibility |
| Administrator | Services, clients, images, storage, users, policies |
| Technician | Boot-failure diagnosis, assignments, PC maintenance |
| Viewer | Read-only status, logs and reports |

## Goals
1. Boot supported Windows clients over LAN from centrally managed storage.
2. Protect shared base images from normal client writes.
3. Give each client an independent overlay.
4. Offer explicit persistent/disposable session policies.
5. Recover consistently from service, host, storage and network failures.
6. Provide low-latency storage under concurrent workloads.
7. Expose actionable boot-stage and performance diagnostics.
8. Provide local management UI and API.
9. Operate without mandatory cloud/internet.
10. Publish compatibility and benchmark evidence, not unsupported claims.

## Non-goals for MVP
Full CCBoot parity; cloud control plane; multi-region storage; automatic GPU/NIC driver injection; universal Windows image portability; production HA/live failover; proprietary image format before raw-image validation; custom Windows kernel disk driver without separate feasibility/security/signing review; guaranteed support for every NIC/firmware/Windows build.

## Target OS policy

| Role | Initial target |
|---|---|
| Primary server host | Windows 11 Pro x64 |
| Optional server host | Windows Server 2022/2025 |
| Legacy server evaluation | Windows 10 Pro x64 with lifecycle/ESU caveats |
| Primary client | Windows 11 x64 |
| Legacy client | Windows 10 x64 |
| Future host | Linux after Windows core stabilizes |

“Server” describes RustDisk's role. Windows Server edition is not inherently required; host compatibility must be proven by tests.

## Key user journeys

### Provision client
Register client; assign boot profile/image/target/write policy; power on; complete PXE/iSCSI/Windows boot; inspect distinct boot and session states.

### Disposable session
Create fresh disposable overlay; route writes to it; discard only after controlled disconnect and policy check.

### Persistent session
Use persistent overlay; commit writes under documented durability semantics; retain across supported restarts.

### Image update
Create maintenance branch; update via authorized maintenance client; validate candidate; promote immutable version; keep active sessions pinned; permit rollback.

### Recovery
Detect incomplete state; replay valid transactions; quarantine uncertain data; preserve base image; provide operator recovery options.

## MVP scope

**P0 must have:** Windows 11 Pro x64 host prototype; PXE/iPXE for supported physical clients; iSCSI target adequate for selected boot path; raw-image virtual disk; read-only shared base; per-client COW; persistent/disposable policies; flush/order/recovery semantics; client registration and assignment; service diagnostics; physical Windows boot and isolation tests.

**P1 should have:** local dashboard; authenticated API/RBAC/audit; image versioning; server RAM read cache; metrics/alerts; backup/restore; tested multi-NIC configuration.

**Later:** game disks, personal disks, client-side cache/local write-back, Hybrid SSD, hardware profiles, replication/HA, Linux host, optional remote management.

## UX requirements
Setup guides network/storage prerequisites. DHCP conflict warning before DHCP server enablement. Destructive actions require authorization and confirmation. Dashboard distinguishes client discovery, boot-file delivery, iSCSI connection, verified OS boot, and healthy session. Diagnostics are sanitized. Unsupported hardware is visible.

## Success measures
MVP: at least one documented physical profile completes full Windows diskless boot; multiple clients share base with isolated writes; persistent/disposable behavior correct; recovery tests pass; base is unchanged; boot-stage diagnosis works; benchmark harness is repeatable.

Competitive success: fair CCBoot comparison and measured improvement in at least one high-value area without unacceptable reliability/usability trade-off.

## Constraints and assumptions
Network boot depends on firmware/NIC/driver. Windows iSCSI continuation remains a critical unknown until tested. Target availability alone does not guarantee Windows boot. DHCP/PXE must coexist safely. Windows 11 Pro is the first host target. Public CCBoot docs do not reveal every proprietary detail.

## Open decisions
Physical NIC/hardware matrix; minimum/maximum 0.1 clients; default DHCP/ProxyDHCP workflow; overlay format and sector size; local authentication and recovery; license/commercial model; first customer segment feature priorities.
