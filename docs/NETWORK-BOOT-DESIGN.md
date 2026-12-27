# RustDisk Network Boot Design

Version 1.0 | Research plan; Windows boot continuation is not proven.

## Objective
Define every stage from client firmware to Windows system volume. Separate firmware PXE discovery, bootloader delivery, iPXE configuration, iSCSI target access, and Windows boot continuation. Success at one stage does not prove the next.

## Candidate flow

    UEFI client firmware
      -> DHCP/PXE discovery
      -> Existing DHCP + RustDisk ProxyDHCP
         (or RustDisk DHCP on an isolated network)
      -> TFTP first-stage iPXE EFI binary
      -> iPXE fetches script/config (HTTP candidate)
      -> Registered client ID selects boot profile
      -> iSCSI discovery and login
      -> SAN boot / iBFT handoff where supported
      -> Windows boot loader and required NIC driver
      -> Windows system volume on remote disk

Capture actual behavior for every supported hardware profile.

## DHCP/PXE packet milestone
RustDisk has a bounded, side-effect-free DHCPv4 BOOTREQUEST parser. It validates the fixed header and option lengths, supports RFC 2131 option overload, decodes PXE identity options 60/93/94/97 and nested option-43 suboptions 6/8/9/10/12/71, handles multiple boot-server groups, and applies the default boot item type 0/layer 0 when suboption 71 is absent.

A pure PXE Boot Server ACK encoder is also implemented. It copies transaction/client identity, preserves relay information, places the already assigned client IP in yiaddr (ciaddr is cleared), provides a configured TFTP next-server address in siaddr, and includes a validated relative boot filename in the BOOTP file field and option 67. Credentials requests are rejected until their authentication/integrity flow exists. Neither the parser nor encoder allocates leases, opens sockets, or sends packets. See [DHCP parser and PXE ACK notes](DHCP-PARSER.md).

## DHCP modes
**ProxyDHCP-first:** When an existing DHCP server leases addresses, RustDisk provides PXE boot information without competing to lease addresses. Validate on actual network equipment.

**Built-in DHCP:** Only for isolated labs or carefully controlled deployments. Require explicit interface/scope selection and warn about existing DHCP.

Safety: never bind DHCP to all interfaces silently; validate interface/scope; detect likely conflicts; log offers and boot assignments; show active mode; provide immediate stop/disable.

## TFTP and HTTP
Use TFTP for the small first-stage artifact where firmware requires it. After iPXE starts, evaluate HTTP for scripts and larger assets.

Restrict paths to approved boot directory; prevent traversal; limit transfer size/concurrency; log client and asset; verify checksums/signatures; update assets atomically with rollback.

## iPXE integration
iPXE is an integration candidate, not assumed RustDisk-owned code. Evaluate UEFI/BIOS builds, SAN/iSCSI commands, iBFT, NIC driver coverage, Secure Boot/signing, reproducible build, license obligations, update/vulnerability process.

Reference: https://ipxe.org/sanboot

Generate client-specific config from validated profiles. Never interpolate untrusted client input into executable boot scripts without allowlisting and escaping.

## Critical Windows boot continuation gate
The selected Windows build must continue from the remote disk after firmware/bootloader handoff. An iPXE connection alone is insufficient.

Experiment:
1. Select physical UEFI client; record board firmware, NIC, driver and firmware versions.
2. Validate PXE and iPXE.
3. Validate iSCSI discovery/login and LUN reads.
4. Inspect expected iBFT/SAN information and Windows consumption.
5. Validate Windows boot components and NIC driver path.
6. Test cold boot, warm reboot, reconnect, link interruption and target restart.
7. Repeat on a second NIC/motherboard family.
8. Record exact Windows edition/build and settings.

If this is unreliable on the target matrix, pause and reassess. Do not begin a custom Windows kernel network-disk driver without separate feasibility, signing, security and maintenance review.

## Identity and profiles
A client has a RustDisk UUID, approved MACs, optional authorized asset metadata, boot profile, image version, target/LUN and overlay policy. MAC is a locator, not strong authentication. Use segmentation and supported initiator authentication as additional controls.

## Test network
Use dedicated server NIC/VLAN, separate management access where possible, controlled DHCP, static/reserved server IP, known MTU/link speed, managed switch counters, and no production clients during early DHCP tests. Do not enable jumbo frames by default.

## Boot-stage observability
Track DHCP/PXE request; selected boot config; boot-file request/transfer; iPXE script fetch; iSCSI discovery/login; LUN exposure; OS boot verification only when a trustworthy signal exists. The server may need a client agent or external signal to know Windows completed boot. Do not label iSCSI connected as “Windows booted”.

## Security
Bind to configured interfaces; restrict assets; validate packet lengths/opcodes/client values; apply limits; document PXE/TFTP exposure on untrusted LAN; sign artifacts where supported; never put secrets in boot scripts/logs. CHAP is authentication, not transport encryption.

## Test matrix

| Dimension | Initial coverage |
|---|---|
| Firmware | UEFI x64 first |
| Legacy BIOS | Later if required |
| NICs | Two or more physical NIC families |
| DHCP | ProxyDHCP with external DHCP; isolated built-in DHCP |
| Transport | TFTP bootstrap; HTTP after iPXE where supported |
| iSCSI | Discovery, login, read/write, flush, disconnect |
| Windows | Exact edition/build recorded |
| Failure | DHCP conflict/absence, missing TFTP, target outage, link loss |
| Security | Malformed packets, unauthorized initiator/target |

Protocol references: https://ipxe.org/sanboot ; https://www.rfc-editor.org/rfc/rfc7143
