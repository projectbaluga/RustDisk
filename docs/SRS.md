# RustDisk Software Requirements Specification

Version 1.0 | Initial baseline; refine as prototypes mature.

Each requirement has a unique ID and verification method. “Shall” means required within the stated release scope.

## Functional requirements

### Service/configuration
| ID | Priority | Requirement | Verification |
|---|---|---|---|
| SYS-001 | P0 | Validate config before enabling network/storage services. | Unit/integration |
| SYS-002 | P0 | Expose service health and startup/shutdown state. | Integration |
| SYS-003 | P0 | Stop accepting sessions and close storage safely at shutdown. | Shutdown test |
| SYS-004 | P0 | Invalid config fails visibly, not with unsafe defaults. | Negative test |
| SYS-005 | P1 | Export diagnostics with secrets redacted. | Security test |

### Network boot
| ID | Priority | Requirement | Verification |
|---|---|---|---|
| BOOT-001 | P0 | Provide/integrate PXE config for registered clients. | Physical client |
| BOOT-002 | P0 | DHCP server and ProxyDHCP are distinct explicit modes. | Integration |
| BOOT-003 | P0 | Warn before DHCP server activation on a network likely to have existing DHCP. | UI/integration |
| BOOT-004 | P0 | Select boot profile from registered identity and validated MAC. | Integration |
| BOOT-005 | P0 | Serve boot files with integrity and useful failure diagnostics. | Integration |
| BOOT-006 | P0 | Validate UEFI x64 on physical hardware. | Hardware |
| BOOT-007 | P1 | Add legacy BIOS only for supported hardware matrix. | Hardware |
| BOOT-008 | P1 | Secure Boot uses documented signing/trust workflow. | Security/hardware |

### iSCSI/SCSI
| ID | Priority | Requirement | Verification |
|---|---|---|---|
| ISCSI-001 | P0 | Support discovery/login for selected initiator/boot path. | Protocol |
| ISCSI-002 | P0 | Expose targets/LUNs only to authorized initiators. | Authorization |
| ISCSI-003 | P0 | Implement/test SCSI commands required by the selected path. | Conformance |
| ISCSI-004 | P0 | Validate LBA bounds, lengths and logical block size. | Property/integration |
| ISCSI-005 | P0 | Implement required flush/FUA or explicitly reject unsupported semantics. | Fault injection |
| ISCSI-006 | P0 | Session loss/reconnect cannot expose stale or cross-client state. | Network fault |
| ISCSI-007 | P1 | Support CHAP where configured. | Security |
| ISCSI-008 | P1 | Bound parser input, transfer size, connections and resources. | Fuzz/load |

### Image/block
| ID | Priority | Requirement | Verification |
|---|---|---|---|
| IMG-001 | P0 | Register raw image with explicit capacity and sector size. | Integration |
| IMG-002 | P0 | Present normal-client base image read-only. | Negative write |
| IMG-003 | P0 | Validate block offsets, lengths and alignment. | Property test |
| IMG-004 | P0 | Identify images by stable ID and immutable version. | Integration |
| IMG-005 | P1 | Verify image integrity with documented hash scheme. | Corruption test |
| IMG-006 | P1 | Support safe clone, backup and restore. | Recovery test |

### COW/write-back
| ID | Priority | Requirement | Verification |
|---|---|---|---|
| COW-001 | P0 | Each client has independent writable overlay. | Multi-client isolation |
| COW-002 | P0 | Reads resolve overlay first, then base. | Reference comparison |
| COW-003 | P0 | Normal writes never modify shared base. | Base hash |
| COW-004 | P0 | Persistent and disposable policies are distinct and visible. | Integration |
| COW-005 | P0 | Acknowledge durable write only after required persistence point. | Crash injection |
| COW-006 | P0 | Detect incomplete/corrupt metadata and fail safely. | Recovery |
| COW-007 | P0 | Reset one overlay without affecting other clients or base. | Multi-client |
| COW-008 | P1 | Expose overlay allocation, capacity and health. | Metrics |
| COW-009 | P1 | Support overlay backup/export and retention. | Restore |

### Client/control plane
| ID | Priority | Requirement | Verification |
|---|---|---|---|
| CLIENT-001 | P0 | Register and remove clients. | API/UI |
| CLIENT-002 | P0 | Map stable internal ID to approved MAC addresses. | Validation |
| CLIENT-003 | P0 | Assign image, target, boot profile and overlay policy. | Integration |
| CLIENT-004 | P0 | Distinguish discovery, boot delivery, iSCSI login and verified OS boot. | State test |
| CLIENT-005 | P1 | Group clients and support safe bulk changes. | API/UI |
| CLIENT-006 | P1 | Authorize and audit destructive actions. | Security |
| API-001 | P1 | Provide versioned authenticated management API. | API/security |
| API-002 | P1 | Enforce role-based authorization. | Authorization |
| API-003 | P1 | Expose metrics without blocking storage I/O. | Load test |
| API-004 | P1 | Provide structured logs and sanitized diagnostics. | Integration |
| API-005 | P1 | Audit administrative state changes. | Audit test |

## Non-functional requirements

### Data integrity and durability
- NFR-DATA-001: Every storage transaction has defined atomicity and recovery.
- NFR-DATA-002: Flush/FUA/order semantics are documented across iSCSI, virtual disk, overlay and host storage.
- NFR-DATA-003: Acknowledged durable writes survive the failure classes promised by the release.
- NFR-DATA-004: Normal clients cannot modify base.
- NFR-DATA-005: Storage exhaustion fails visibly; writes are not dropped or redirected to base.

### Performance
- NFR-PERF-001: Measure sequential/random throughput, IOPS, p50/p95/p99, CPU, RAM and network.
- NFR-PERF-002: Claims disclose hardware, OS, image, clients, cache, workload, duration and repetitions.
- NFR-PERF-003: Management/monitoring does not introduce unbounded storage latency.
- NFR-PERF-004: Queues, memory, sessions and overlays are bounded.

### Security/reliability/maintenance
- NFR-SEC-001: Management requires authentication.
- NFR-SEC-002: Privileged actions require authorization and audit.
- NFR-SEC-003: Secrets never appear in logs/diagnostics.
- NFR-SEC-004: Network input is validated and resource-limited.
- NFR-SEC-005: CHAP is not described as encryption.
- NFR-REL-001: Recover or fail safely after unexpected termination.
- NFR-REL-002: Validate storage metadata before writable target exposure.
- NFR-REL-003: Quarantine uncertain data rather than guessing at repair.
- NFR-REL-004: Test restoration, not just backup creation.
- NFR-COMP-001: Publish host/client OS, firmware and NIC matrix per release.
- NFR-MAINT-001: Record protocol/storage/security/host decisions as ADRs.
- NFR-MAINT-002: Critical code receives unit, property, integration and fault tests.

## Client state model
Distinguish Discovered, Registered, Boot configuration served, Bootloader served, iSCSI discovery/login, Target connected, OS boot verified (only with trustworthy signal), Session healthy, Disconnecting, Disconnected, Recovery required, and Quarantined.

## Traceability
Every requirement maps to implementation module, test/procedure, evidence/report, and release. A requirement without a verification method is incomplete; a feature without acceptance evidence is not complete.
