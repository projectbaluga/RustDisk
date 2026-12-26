# RustDisk Security Baseline and Threat Model

Version 1.0 | Initial baseline; review before network-facing production release.

## Objectives
Protect shared images/client data; prevent cross-client overlay access; prevent unauthorized administration; handle malformed network input; protect secrets; support secure local administration without mandatory cloud.

## Assets
Base images/versions; client overlays/write-back; iSCSI targets/sessions; client registry; admin credentials/API tokens/CHAP secrets/TLS keys; boot artifacts/scripts; storage metadata/journals/backups; audit logs and diagnostics.

## Threat scenarios
Unauthorized device attempts PXE or target access; client spoofs another MAC/client ID; compromised client sends malformed iSCSI/SCSI commands; local user modifies image/config; admin credentials compromised; rogue DHCP redirects clients; network attacker observes/modifies unencrypted traffic; crash/power/storage failure leaves partial metadata; dependency/boot artifact compromised; diagnostics expose secrets or client data.

## Security boundaries

### Management
Require authentication. Enforce role-based authorization. Use TLS for remote management; bind locally or to trusted management interface by default. Apply session/origin/CSRF controls. Support revocation and secure secret storage. Audit config and destructive changes.

### Boot
Bind DHCP/ProxyDHCP/TFTP/HTTP only to configured interfaces. Restrict asset paths. Validate packets and requests. Warn about DHCP conflicts. Sign artifacts where supported. MAC is not cryptographic identity.

### Storage
Authenticate initiators where supported. Use VLAN/firewall segmentation. Enforce target/LUN ACLs. Validate SCSI command/LBA/length/session. Apply per-client quotas. Protect base via read-only policy and filesystem ACLs. Enforce single-writer overlay ownership. Fail closed on uncertain metadata/authorization.

### Host
Elevate only for operations that require it. Run service with least privileges compatible with networking/storage. Restrict image/overlay/key/config ACLs. Protect binaries and updates. Document firewall ports. Avoid broad antivirus exclusions.

## Authentication and encryption
Management authentication and iSCSI authentication are separate. RustDisk now has a loopback-only CHAP-MD5 login prototype with one-way and mutual authentication, an in-memory exact-InitiatorName credential map, OS CSPRNG-generated 128-bit challenge/secret helpers, constant-time response comparison, and zeroization for in-memory secret objects. It is not yet an operational credential provider: persistent credential storage is not implemented, the normal CLI is not wired to CHAP, target ACL enforcement is not complete, and the listener remains loopback-only. CHAP authenticates an iSCSI initiator but does not encrypt the data stream.

Never store plaintext passwords or CHAP secrets in config/database/logs/scripts. The current in-memory CHAP store is for prototype/testing only and is not persisted. Before production integration, use a protected OS credential provider (Windows DPAPI or an equivalent credential vault), define secure provisioning/rotation/ACL behavior, and ensure secrets never appear in diagnostics. Use established password hashing for local credentials; choose parameters during implementation review. Use TLS for management. If iSCSI confidentiality is required, evaluate network-layer protection such as IPsec or a controlled storage VLAN; do not describe CHAP as encryption.

## Initial roles
- Owner: full user, service, storage and recovery authority
- Administrator: routine server/client/image/storage management
- Technician: assigned client operations and diagnostics
- Viewer: read-only status and reports

Overlay reset, image deletion/promotion/rollback, target changes and network/service changes require authorization and audit.

## Network safety
No DHCP service starts automatically on all interfaces. ProxyDHCP is preferred first if an external DHCP exists. Expose only required ports. Apply connection/transfer/command/memory limits. Validate client names, paths, MACs and boot variables.

## Storage safety
Normal clients cannot write to base. Overlays are scoped to one client and image version. Validate journal sequence/checksums on recovery. Quarantine corrupt overlays rather than guessing repair. Write-back exhaustion fails visibly. Backups/exports use live-data access controls. Do not promise physical SSD erasure from logical deletion alone.

## Supply chain and licensing
Pin dependencies; review lockfile changes; run advisory/license inventory; inspect build scripts; review iPXE file-specific licensing; preserve notices; sign releases; keep signing keys out of source and CI logs.

## Logging and privacy
Never log passwords, tokens, CHAP secrets, private keys, or sensitive boot scripts. Minimize/redact client identifiers in diagnostics. Rotate logs and restrict access. Treat logs/dumps as sensitive.

## Security tests
Authentication bypass, CHAP wrong-secret/unknown-initiator/mutual-authentication failures, challenge replay, role separation, target/LUN ACL, protected credential storage/rotation, role escalation, session/CSRF, DHCP spoof/conflict, malformed protocol fuzzing, path traversal, cross-client overlay isolation, Windows ACL/privilege, secret redaction, dependency and artifact verification.

## Release gate
No production release with unresolved critical/high issue enabling remote compromise, unauthorized access, cross-client exposure, base-image modification, or silent data loss.
