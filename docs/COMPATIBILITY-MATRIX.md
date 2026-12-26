# RustDisk Compatibility Matrix

Version 0.1 | Status: proposed target matrix; no platform is certified by this document.

## 1. Operating system targets

| Role | OS | Product intent | Current evidence |
|---|---|---|---|
| Primary server host | Windows 11 Pro x64 | First development and lab target | Not tested by RustDisk yet |
| Optional server host | Windows Server 2022/2025 | Additional deployment option | Not tested |
| Legacy server host | Windows 10 Pro x64 | Legacy compatibility evaluation only | Not tested; lifecycle/ESU policy required |
| Primary diskless client | Windows 11 x64 | MVP target | Full iSCSI boot not yet proven |
| Legacy diskless client | Windows 10 x64 | Secondary compatibility target | Not tested |
| Future server host | Linux x86_64 | Long-term possible port | Out of MVP scope |

A machine running RustDisk services is the server by role. Windows Server edition is optional; it is not an inherent requirement. Actual support and client capacity must be demonstrated on each host OS.

## 2. Firmware and boot modes

| Mode | Priority | Status | Notes |
|---|---|---|---|
| UEFI x64, Secure Boot off | P0 investigation | Not tested | First physical PoC |
| UEFI x64, Secure Boot on | Later P1 | Not tested | Requires compatible signed boot chain |
| Legacy BIOS x64 | P1 if customer need exists | Not tested | Separate boot artifact/config |
| ARM64 UEFI | Out of MVP | Not tested | Requires separate bootloader/NIC/client validation |

## 3. Network boot services

| Capability | Priority | Status | Notes |
|---|---|---|---|
| ProxyDHCP with existing address DHCP | P0 | Not implemented | Preferred first lab mode |
| RustDisk DHCP on isolated test VLAN | P0 test only | Not implemented | Must never auto-enable on all interfaces |
| TFTP first-stage delivery | P0 | Not implemented | Firmware compatibility required |
| HTTP boot assets after iPXE | P0/P1 | Not implemented | Verify iPXE support |
| Per-client boot profile selection | P0 | Not implemented | Stable internal client ID plus validated MAC mapping |
| Secure Boot signing | P1 | Not implemented | Independent security/licensing workflow |

## 4. iSCSI and storage dimensions

| Dimension | Initial policy | Evidence |
|---|---|---|
| Target role | RustDisk iSCSI target | Not implemented |
| Initial LUNs | One direct-access LUN, LUN 0 | Not implemented |
| TCP connections per session | One initially | Not implemented |
| ErrorRecoveryLevel | 0 initially | Not implemented |
| MCS/multipath | Not in MVP | Not implemented |
| Logical block size | To be selected after client tests | Open |
| 512-byte sectors | Candidate | Not tested |
| 4096-byte sectors | Candidate | Not tested |
| CHAP | Required before shared-LAN deployment | Not implemented |
| COW per-client overlay | P0 | Not implemented |
| Persistent/disposable policy | P0 | Not implemented |

## 5. Hardware compatibility record

Each passing profile must record:
- Server motherboard/CPU/RAM/firmware
- Server NIC model/driver/link speed
- Storage device model/firmware/interface
- Filesystem and volume allocation details
- Client motherboard/UEFI version
- Client NIC model/firmware/Windows driver
- Switch model/firmware/VLAN/MTU
- iPXE artifact hash and build config
- Windows edition/build
- Boot and recovery test outcome

Do not use labels such as “all UEFI PCs supported” or “all Intel/Realtek NICs supported”. Publish exact tested models and versions.

## 6. Support-state definitions

- **Planned:** product target only; no code or test evidence.
- **Prototype:** experimental code exists; not reliable or supported.
- **Tested:** repeatable tests pass on an identified configuration.
- **Supported:** release acceptance and support documentation completed.
- **Unsupported:** intentionally out of scope or known not to work.
- **Unknown:** not enough evidence.

## 7. CCBoot-derived server hardware profiles

See [Reference Hardware Profiles](REFERENCE-HARDWARE-PROFILES.md) for CCBoot's published CPU/RAM/storage/network sizing examples and the proposed RustDisk test classes. The reference is not a RustDisk-certified minimum or performance guarantee. CCBoot's general RAM table and individual hardware examples do not perfectly align; preserve both as cited references and validate RustDisk independently.

## 8. Release matrix policy

Every release must update this file and attach its test evidence. A passing iPXE stage does not mean Windows OS boot is supported. A passing one-client boot does not imply multi-client capacity. A passing lab run does not imply Secure Boot compatibility.
