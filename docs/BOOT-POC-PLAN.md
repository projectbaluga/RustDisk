# RustDisk Physical Windows Diskless Boot Proof of Concept

Version 0.1-draft | Required go/no-go experiment before production boot architecture is committed.

## 1. Objective

Determine whether a supported physical Windows 11 x64 client can complete its entire boot process from a RustDisk iSCSI LUN over UEFI/PXE using a repeatable, supportable path.

The test must prove more than iPXE network access or iSCSI login.

## 2. Technical basis and limitation

Microsoft's iSCSI boot component testing documentation describes a boot component with pre-boot initiation code, an iBFT implementation, and driver support. It explains that iBFT passes information Windows needs to continue loading after the OS loader/kernel handoff.

iPXE sanboot documentation says a SAN device can be described through an appropriate mechanism such as iBFT for iSCSI.

References:
- Microsoft iSCSI Boot Component Testing Prerequisites: https://learn.microsoft.com/en-us/windows-hardware/test/hlk/testref/iscsi-boot-component-testing-prerequisites
- Microsoft ACPI system description tables / iBFT: https://learn.microsoft.com/en-us/windows-hardware/drivers/bringup/acpi-system-description-tables
- iPXE sanboot: https://ipxe.org/cmd/sanboot
- iPXE sanbootconf: https://ipxe.org/sanbootconf

Important: the Microsoft HLK prerequisites page contains older OS-specific hardware/software examples. It is not proof of Windows 11 compatibility. The iPXE sanbootconf page describes legacy Windows XP/Server 2003 use cases; do not assume it solves Windows 10/11 boot. Validate the actual Windows build, firmware, NIC, and driver.

## 3. Lab safety

Use a dedicated isolated VLAN/switch. Do not enable RustDisk DHCP on a production LAN. Use a disposable test image and non-production client. Keep local recovery media available. Record server/client firmware, OS build, NIC model, driver, switch, and cable. No production data or valuable disks.

## 4. Required equipment

- RustDisk server test host running Windows 11 Pro x64
- Dedicated local NVMe/SSD for raw test image and overlay
- One UEFI x64 client with known NIC support
- Second client/NIC family before broad MVP support
- Managed or isolated switch with link/counter visibility
- Local recovery media for client
- Packet capture capability

## 5. Initial RustDisk test hardware profile

Use docs/HARDWARE-SIZING.md as the default planning baseline. For the first PoC, use the validation profile: a modern multi-core server CPU, 32 GB RAM, a dedicated SSD/NVMe for the disposable raw test image and overlay data, and a wired 10GbE server link where available. A wired 1GbE UEFI client is sufficient for initial boot-path validation; use faster client links for throughput testing.

This is a provisional RustDisk lab profile, not a certified minimum or a promise of client capacity. Record the exact components and any deviations in the test report.

For subsequent load tests, use the client-count test bands in docs/HARDWARE-SIZING.md. Increase the number of concurrent clients only after single-client boot, storage correctness, and recovery tests pass.

## 6. Experiment stages

### A — Firmware and PXE
1. Record UEFI firmware/network stack settings.
2. Validate external DHCP with RustDisk ProxyDHCP on isolated network.
3. Capture DHCP/PXE and verify boot filename/interface.
4. Confirm no unintended address leasing or DHCP conflict.

Pass: intended client receives correct boot configuration repeatedly.

### B — Bootloader delivery
1. Deliver selected UEFI iPXE artifact through PXE/TFTP.
2. Record artifact hash, build version, and per-target license analysis.
3. Fetch diagnostic script over HTTP where supported.
4. Verify client identity/profile selection.

Pass: iPXE starts consistently and gets the correct profile.

### C — iSCSI target and SAN access
1. Start disposable raw-image-backed target.
2. Connect using iPXE SAN attach/boot path.
3. Read known sectors and compare expected data.
4. Verify LUN capacity and sector size.
5. Verify iBFT presence/content using a documented firmware/OS inspection method.
6. Test failed login, disconnect, and target unavailability.

Pass: boot environment accesses the expected LUN with correct target identity/parameters.

### D — Windows handoff
1. Determine whether firmware/bootloader exposes required iBFT/SAN information.
2. Confirm selected Windows build has a supported boot-capable path and NIC driver.
3. Attempt Windows Setup/boot from remote LUN using selected documented method.
4. Capture exact handoff point and error code if it stops.
5. Do not use undocumented legacy helpers as a substitute for supported Windows components.

Pass: Windows continues past loader/kernel handoff and completes boot from remote system disk.

### E — Storage behavior
1. Write known patterns from Windows.
2. Flush and shut down cleanly.
3. Reboot and verify persistence.
4. Reboot with fresh disposable overlay and verify reset.
5. Verify base-image checksum unchanged.
6. Terminate server service abruptly in a disposable test.
7. Interrupt network and restart target under controlled conditions.

Pass: results match durability policy; no base-image mutation or unexplained corruption.

### F — Compatibility
Repeat successful flow on at least one additional NIC/motherboard family. Record differences.

Pass: MVP compatibility profile is explicit and repeatable; do not claim universal UEFI/NIC support.

## 7. Evidence per run

Record date/build/commit; server OS build, CPU/RAM, storage model/firmware/filesystem; client motherboard/UEFI, NIC/firmware/driver; boot mode/Secure Boot; DHCP mode and packet capture; iPXE hash and artifact-license report; target IQN/LUN/sector size/negotiated parameters; iBFT availability and sanitized fields; Windows build and boot drivers; stage timestamps/results; error codes/logs/recovery; base checksum before/after.

## 8. Go/no-go criteria

**GO:** Physical Windows 11 client reliably completes boot, read/write, and repeat reboot tests with intended image/overlay workflow.

**CONDITIONAL GO:** Works only on documented hardware profile. Narrow MVP matrix and test additional hardware before broader claims.

**NO-GO / architecture review:** Windows cannot continue after iPXE/iBFT handoff, requires unsupported legacy components, or cannot meet durability/recovery. Pause broad feature work and investigate supported alternatives such as NIC/HBA firmware iSCSI boot. Do not automatically start a custom Windows kernel driver effort.

## 9. Deliverable

Signed-off POC report with packet captures, sanitized logs, hardware matrix, boot-stage results, storage validation, and explicit decision.
