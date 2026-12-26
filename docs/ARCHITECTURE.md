# RustDisk High-Level Architecture

Version 1.0 | Proposed; subject to prototype evidence.

The current repository has an early loopback-only iSCSI TCP prototype in rustdisk-server, connected to the SCSI command processor and COW storage. It is a validation scaffold, not the final service architecture: unauthenticated login is restricted to loopback, and CHAP, digest support, R2T/Data-Out, multi-session management, PXE services and Windows boot continuation remain open.

## Goals
Separate boot, block storage, overlays and management. Keep the critical I/O path independent of dashboard/database activity. Support Windows 11 Pro x64 first without Windows Server-only roles. Abstract platform-specific I/O. Start as a modular monolith, not premature microservices.

## Logical system

    Management workstation
             | HTTPS / WebSocket
             v
    +-------------------- RustDisk Server ----------------------+
    | Control plane                 | Data plane                |
    | REST API / dashboard          | DHCP / ProxyDHCP / TFTP   |
    | Authentication / RBAC         | PXE / iPXE profiles      |
    | Client and image catalog      | iSCSI target / SCSI      |
    | Audit / metrics / config      | Virtual block / COW      |
    | SQLite metadata (candidate)   | Cache / storage backend  |
    +-------------------------------+---------------------------+
                                    |
                                LAN / VLAN
                         +----------+----------+
                         |          |          |
                      Client A   Client B   Client C
                      Overlay A  Overlay B  Overlay C

The first deployable may host these modules in one Windows service process. Internal task queues, state ownership and resource limits must still separate control-plane work from storage I/O.

## Components

| Component | Responsibility | Boundary |
|---|---|---|
| Core/domain | IDs, policies, errors, shared types | No OS I/O |
| Service host | Windows service lifecycle and shutdown | Controlled stop |
| Boot | DHCP/ProxyDHCP, TFTP/HTTP, profiles | No DHCP disruption |
| iPXE integration | Approved boot artifacts/config | License/signing review |
| iSCSI target | Discovery, login, sessions, command dispatch | Early loopback prototype only; full implementation and LAN authentication remain open |
| SCSI | LUN behavior and command validation | Initial READ/WRITE(10/16), INQUIRY, capacity and sense subset; strict bounds |
| Block layer | Virtual disk LBA operations | No DB in hot path |
| Raw-image reader | Bounded, positional reads from image files | Read-only handle; capacity fixed at open |
| Image manager | Image IDs and immutable versions | Normal clients read-only |
| Overlay | Per-client mapping, journal, recovery | Client isolation |
| Cache | Bounded, version-aware cache | Correct invalidation |
| Storage backend | Windows file/device I/O | Flush/alignment semantics |
| Control API | Authenticated admin operations | No storage lock coupling |
| Metadata DB | Client/image/policy metadata | Not block data source |
| Observability | Logs, metrics, diagnostics | Bounded overhead/redaction |

## Proposed workspace

    crates/
      rustdisk-core/
      rustdisk-config/
      rustdisk-server/
      rustdisk-db/
      rustdisk-boot/
      rustdisk-iscsi/
      rustdisk-scsi/
      rustdisk-block/
      rustdisk-image/
      rustdisk-overlay/
      rustdisk-cache/
      rustdisk-storage/
      rustdisk-api/
      rustdisk-security/
      rustdisk-monitor/
      rustdisk-cli/
    web/
    tests/

This is a direction, not a requirement to create every crate immediately. Split crates when ownership and API boundaries are clear.

## Technology candidates

| Area | Candidate | Status |
|---|---|---|
| Language | Rust stable | Direction selected |
| Async runtime | Tokio | Candidate; profile Windows I/O |
| HTTP API | Axum | Candidate |
| Metadata DB | SQLite | Candidate, control plane only |
| Serialization | Serde | Candidate |
| Logging | tracing | Candidate |
| Metrics | Prometheus-compatible | Candidate |
| Bootloader | iPXE | Integration candidate; license review required |
| iSCSI target | Rust implementation or audited library | Not selected |
| UI | Leptos or separate web frontend | Not selected |
| Initial backing | Raw disk image | Direction |
| Windows I/O | Overlapped I/O / IOCP-backed implementation | Prototype required |

Evaluate dependencies for protocol completeness, Windows support, security, maintenance, license, tests and performance—not language alone.

## Control plane and data plane
Control plane: users, roles, clients, images, targets, assignments, network settings, audit and monitoring. SQLite may be used initially.

Data plane: DHCP/PXE, TFTP/HTTP, iSCSI sessions, SCSI commands, block I/O, overlays, cache and backing storage.

The database must not be queried per block read/write. Hot-path metadata belongs in bounded indexes backed by durable storage metadata.

## Read and write paths
Read: validate session/LUN/range; resolve the client's overlay; read mapped overlay blocks; otherwise read from the immutable base version; consult cache only with correct image-version and overlay-generation keys.

Write: validate target and policy; reject writes to read-only base; write into the client overlay; persist data and metadata under durability contract; publish mapping atomically; acknowledge only at required persistence point. Never modify the shared base for a normal client.

## Windows host considerations
Windows 11 Pro x64 is the primary host target. Avoid mandatory Windows Server roles, SMB backing data paths, Microsoft's iSCSI Target Server role, domain membership, or internet access.

Still validate Windows file sharing, sparse files, alignment, buffered/unbuffered and overlapped I/O, flush semantics, service privileges, ACLs, firewall, antivirus interaction and recovery. A user-mode server does not bypass filesystem or device power-loss limitations.

## Boot-path dependency
Client firmware -> DHCP/PXE or ProxyDHCP -> iPXE bootstrap -> profile/script -> iSCSI discovery/login -> SAN/iBFT handoff as applicable -> Windows loader/NIC driver -> Windows system volume on remote disk.

Windows boot continuation is a proof-of-concept gate. An iPXE login alone is not a full Windows boot test.

## Metadata and ownership
SQLite is control-plane metadata only. The storage engine owns block data, overlay map, journal and recovery. One authoritative writer per client overlay. Image versions are immutable for normal sessions. Session-to-image mapping remains stable. Multi-server sharing requires explicit locking/fencing.

## Failure domains
Handle boot service failure, API failure, iSCSI disconnect, backend I/O failure, full write-back volume, process/host crash, network interruption and corrupt metadata independently. Dashboard failure must not corrupt storage. One overlay failure must not corrupt another client or the base.

## Open decisions
Windows boot continuation; iSCSI implementation and SCSI command set; sector size; overlay/journal layout; Windows I/O and durability; cache coherence; UI framework; project and third-party licenses.
