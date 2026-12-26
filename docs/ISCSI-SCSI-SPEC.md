# RustDisk iSCSI and SCSI Implementation Specification

Version 0.4-draft | Loopback-only TCP prototype with restricted login, segmented reads, and bounded R2T/Data-Out writes; full interoperability remains unproven.

## 1. Scope and role

RustDisk is the iSCSI target. The physical client or boot environment is the iSCSI initiator. The initial target exposes a direct-access block LUN backed by a RustDisk virtual block device.

A successful single READ/WRITE demo is not proof of general-purpose iSCSI compliance. The target must correctly implement its negotiated profile, command sequencing, task/status/sense behavior, and flush semantics for every supported initiator.

The current codebase includes bounded PDU framing and an incremental TCP stream decoder. A restricted login negotiation state machine is connected to a loopback-only TCP listener. The prototype supports login, SCSI Command PDUs, segmented Data-In reads, immediate-data writes, solicited R2T/Data-Out writes, NOP-Out, Text Response, and Logout. The development CLI still uses AuthMethod=None and negotiates HeaderDigest=None/DataDigest=None, one connection, and ErrorRecoveryLevel 0. A separate CHAP-MD5 loopback TCP entry point performs one-way or mutual authentication using exact InitiatorName-to-secret mappings in an in-memory credential store; the exchange has a random 128-bit target challenge, constant-time digest comparison, and post-authentication SCSI inquiry integration coverage. CHAP secret persistence/protection and target ACL enforcement are not yet integrated into the CLI. The write-transfer profile negotiates InitialR2T=Yes, ImmediateData according to the Boolean negotiation rule, FirstBurstLength, MaxBurstLength, MaxOutstandingR2T, and directional MaxRecvDataSegmentLength values. The target permits one outstanding R2T at a time and validates active ITT/TTT, R2TSN, per-R2T DataSN, ExpStatSN, contiguous command-buffer offsets, final-segment placement, negotiated burst sizes, reserved fields, and unsupported AHS. Zero-length Data-Out PDUs are accepted with a bounded per-burst count. Digest verification, task management, full session recovery, multiple outstanding commands, multi-connection sessions, target ACLs, and LAN exposure are not implemented. The current single-command session enforces exact next-CmdSN ordering and uses wrap-safe sequence comparisons for ExpStatSN. Data-In segmentation respects the initiator's negotiated MaxRecvDataSegmentLength (default 8192 bytes; accepted range 512 through 0x00ffffff). Neither the unauthenticated CLI mode nor the CHAP test entry point is permitted on a shared or untrusted LAN.

Normative protocol reference: https://www.rfc-editor.org/rfc/rfc7143

## 2. Initial prototype profile

Keep the first vertical slice intentionally narrow:
- One target portal per test interface.
- One normal session per initiator and one TCP connection per session initially.
- One direct-access LUN (LUN 0) per target.
- ErrorRecoveryLevel 0 initially; reconnect/re-login is a new session unless recovery is explicitly implemented.
- No Multiple Connections per Session in the first prototype.
- No multipath or failover claim in the first prototype.
- The prototype advertises only HeaderDigest=None and DataDigest=None; digest support is disabled.
- Bound connections, sessions, command queue depth, PDU size, and transfer size.
- CHAP and initiator ACL are required before exposing targets on a shared/untrusted LAN. An isolated lab profile may start with strict interface/IP allow-listing.

This is a development constraint, not a claim that these are the only features Windows requires. Log and test every negotiated option.

## 3. iSCSI protocol requirements

### Transport and PDU framing
- TCP stream framing must handle fragmented and coalesced reads; one TCP read is not one PDU.
- Validate Basic Header Segment, AHS length, data segment length, padding, and negotiated maximums before allocation.
- Support HeaderDigest and DataDigest only when negotiated; CRC32C requires test vectors.
- Reject malformed, truncated, oversized, or invalid-sequence PDUs with correct protocol behavior and bounded resource use.
- Never trust initiator-advertised transfer sizes without server-side limits.

### Login and negotiation
- Implement SecurityNegotiation and OperationalNegotiation state transitions.
- Support CHAP-MD5 and mutual authentication for the loopback prototype. Protected credential persistence, target/initiator ACL enforcement, independent initiator interoperability, and confidentiality protection remain required before shared-LAN deployment.
- Explicitly handle InitiatorName, TargetName, SessionType, AuthMethod, HeaderDigest, DataDigest, MaxConnections, InitialR2T, ImmediateData, MaxRecvDataSegmentLength, FirstBurstLength, MaxBurstLength, MaxOutstandingR2T, and ErrorRecoveryLevel where applicable.
- Reject unsupported mandatory or unsafe parameter combinations rather than silently mis-negotiating.
- Separate discovery sessions from normal sessions if SendTargets discovery is implemented.
- Never place CHAP credentials in logs or boot scripts.

### Sequence and task state
Maintain and validate:
- Initiator Task Tag (ITT)
- Target Transfer Tag (TTT), where applicable
- CmdSN, ExpCmdSN, MaxCmdSN
- StatSN and ExpStatSN
- DataSN and expected data sequence
- R2T ordering and offsets
- Per-session negotiated parameters
- Per-connection state and close/failure state

Match commands and responses by task tags. Invalid sequence numbers or out-of-window commands must not be treated as normal I/O. Follow RFC 7143 ordering and data sequencing.

### Data transfer
- Support Data-In for reads.
- Support Data-Out and/or R2T-driven writes according to negotiated parameters.
- Validate transfer lengths, offsets, sequence numbers, and burst/segment limits.
- Handle short, oversized, duplicated, and out-of-order data safely.
- Do not report a SCSI write successful before backing storage meets the defined durability contract.

## 4. Initial SCSI command coverage

This is a candidate baseline for a direct-access block LUN, not an assertion that every Windows build sends only these commands. Capture actual commands during initiator and boot experiments, then update this matrix.

| Command | Initial treatment | Notes |
|---|---|---|
| TEST UNIT READY | Implemented in command processor | Returns GOOD; target readiness state is currently assumed once CowDisk opens |
| INQUIRY | Standard page implemented | VPD pages are not implemented |
| REQUEST SENSE | Implemented | Returns fixed-format sense data for the previous CHECK CONDITION |
| READ CAPACITY (10) | Implemented | Correct last LBA and logical block length for the 32-bit command |
| READ CAPACITY (16) | Implemented | Returns 64-bit last LBA and logical block length |
| READ (10)/(16) | Implemented | Bounds and exact transfer length validated |
| WRITE (10)/(16) | Implemented | Full-block overlay writes; a multi-block SCSI write is committed as one recoverable journal transaction |
| SYNCHRONIZE CACHE (10)/(16) | Implemented conservatively | Accepted because each overlay block write is journal-committed and synced before completion |
| MODE SENSE (6)/(10) | Conservative | Report only supported pages |
| REPORT LUNS | Not implemented | Future extension for multi-LUN support |
| START STOP UNIT | Safe behavior | Must not power down shared server media |
| PREVENT/ALLOW MEDIUM REMOVAL | Implement or defined unsupported | Never pretend removable-media semantics |
| UNMAP | Defer unless required | Must map to safe deallocation/zero behavior |
| WRITE SAME | Defer unless required | Must not affect adjacent blocks |
| Persistent Reservation IN/OUT | Defer for single-server MVP unless required | Required before PR-based clustered ownership claims |
| COMPARE AND WRITE | Defer unless required | Requires atomic block semantics |

For unsupported commands, return a CHECK CONDITION with ILLEGAL REQUEST. The command processor returns typed sense fields, the TCP layer encodes fixed-format sense data, and REQUEST SENSE is supported. Descriptor sense is not implemented. The SCSI command layer caps a single transfer at 16 MiB. TCP Data-In is segmented to the initiator's negotiated receive limit. Writes use a 64 KiB target FirstBurstLength and a 256 KiB target MaxBurstLength by default, reduced when the initiator offers lower values; only one R2T is outstanding. The receiver validates transfer tags, per-sequence DataSN, R2TSN ordering, absolute offsets, ExpStatSN, reserved fields, unsupported AHS, and final flags before handing the complete write buffer to the SCSI layer. Zero-length Data-Out PDUs are accepted with a bounded per-burst count. This is an initial interoperability profile, not a claim of full iSCSI compliance. Never return GOOD while silently ignoring an operation that changes data or device state.

## 5. Status, sense, and unit attention

- Support GOOD and relevant CHECK CONDITION responses.
- Return appropriate sense key/ASC/ASCQ for not-ready, invalid command/field, out-of-range LBA, write-protected LUN, data integrity error, and internal target failure.
- Maintain Unit Attention state where required after reset, media/image change, or capacity change.
- Do not expose internal paths, credentials, or host details in sense data.
- Test fixed and/or descriptor sense formats according to initiator expectations.

## 6. LUN and block-device contract

The block interface defines capacity in logical blocks, logical block size, supported transfers/alignment, read-only state, per-initiator authorization, flush semantics, optional discard behavior, and mapping of host/overlay errors to SCSI sense data.

Select logical sector-size support only after Windows initiator tests. Do not assume 512-byte or 4 KiB logical sectors are universally required or safe.

## 7. Task management and concurrency

- Implement task-management behavior required by the selected profile, including abort/reset behavior established by conformance testing.
- Abort/reset must not free buffers still used by in-flight async writes.
- One LUN may receive concurrent reads and writes; the storage layer must define ordering and conflict semantics.
- Start with a conservative per-LUN scheduling model. Raise queue depth only after ordering and flush tests pass.
- Enforce one authoritative writer per client overlay. Different clients may concurrently read an immutable base.

## 8. Security profile

Bind only to configured interfaces. Apply initiator ACLs and target/LUN authorization. Use CHAP where deployed on shared LAN; protect secrets at rest. Segment storage from management where practical. CHAP is authentication, not confidentiality. Apply per-session memory, transfer, queue, and connection limits.

## 9. Protocol test plan

- Golden PDU encode/decode and CRC32C test vectors.
- Fragmented/coalesced TCP stream tests.
- Login negotiation tests for accepted/rejected values.
- CmdSN/StatSN/ITT sequencing tests.
- R2T/Data-Out and Data-In tests.
- READ/WRITE 10/16 boundaries and overflow tests.
- Sense and Unit Attention tests.
- Flush/FUA behavior tests.
- Session loss, reconnect, logout, abort, and reset tests.
- Malformed packet fuzzing and resource exhaustion tests.
- Interoperability with a userspace initiator and selected physical boot initiator.
- Capture Windows/firmware command traces and reconcile against this matrix.

## 10. Candidate implementation

Potential implementations are listed in DEPENDENCY-LICENSE-AUDIT.md. None is approved for production yet. The chosen implementation must pass this profile, Windows-host build, license, security, and performance reviews.

## 11. Open decisions

Exact Windows 11 command set; digest defaults; discovery/SendTargets; CHAP credential storage; sector size; queue depth and ordering; task-management coverage; persistent reservation requirements; reuse versus independent implementation.
