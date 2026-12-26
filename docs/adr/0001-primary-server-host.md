# ADR-0001: Primary server-host target

- Status: Accepted as initial target; compatibility remains subject to testing
- Date: 2026-12-26

## Context
RustDisk should run on ordinary Windows desktop PCs and must not require Windows Server solely because it provides network boot/iSCSI services. RustDisk will implement its own network/storage services rather than depend on Windows Server-only roles.

Host OS differences still affect service management, networking, file I/O, security and operational limits.

## Decision
- Primary initial server host: Windows 11 Pro x64.
- Optional compatibility target: Windows Server 2022/2025.
- Windows 10 Pro x64: legacy evaluation only, with lifecycle/ESU caveats.
- Linux server: future direction, not MVP commitment.

## Options considered
Windows Server only was rejected as the sole target. Windows 11 Pro first was selected as initial baseline. Windows 10 Pro first was not selected due to lifecycle/security support considerations. Cross-platform first is deferred until storage and boot path are proven.

## Consequences
CI and hardware testing include Windows 11 Pro. Implementation cannot assume Windows Server roles. Installer may require elevation; runtime should use least privilege. Host compatibility must be demonstrated. Optional Windows Server support is not implied until tested.

## Validation
Test Windows service lifecycle, network binding/firewall, backing-file I/O/flush/recovery, DHCP/ProxyDHCP, iSCSI, and physical Windows boot.
