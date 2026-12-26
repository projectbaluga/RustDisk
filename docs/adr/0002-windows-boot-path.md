# ADR-0002: Windows diskless boot path is a proof-of-concept gate

- Status: Accepted
- Date: 2026-12-26

## Context
An iPXE iSCSI login does not prove Windows can continue booting from the remote disk. Firmware, iBFT/SAN handoff, Windows boot components and NIC drivers matter. This is the highest-risk MVP assumption.

## Decision
Do not finalize production boot architecture until a physical Windows client completes the full boot from a RustDisk remote disk. Evaluate iPXE SAN boot/iBFT and supported NIC/firmware combinations first.

## Options considered
Assuming iPXE login is enough is rejected. Physical iPXE SAN/iBFT prototype is selected. A custom Windows kernel network-disk driver is deferred due to signing, security and maintenance. NIC firmware iSCSI boot remains an alternative if target hardware supports it.

## Consequences
Maintain a physical hardware matrix. MVP may need narrowing if boot continuation is not viable. No Windows diskless support claim before end-to-end tests pass.

## Validation
Record board/firmware, NIC/driver, boot mode, Windows edition/build, iPXE artifact, iBFT behavior, and repeated boot/reboot results.
