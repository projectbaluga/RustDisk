# RustDisk Hardware Sizing and Lab Profiles

Version 0.1 | Provisional engineering estimates | 2026-12-26

## 1. Purpose

This document defines initial RustDisk server, client, storage, and network planning profiles. The values are estimates for organizing development and load tests. They are not certified minimum requirements, purchasing guarantees, or promises of supported client capacity.

Actual requirements depend on image size, concurrent boot activity, read/write mix, cache hit rate, overlay write volume, client workload, and acceptable latency. Every supported capacity claim must be established by repeatable tests on identified hardware.

## 2. Server planning profiles

| Profile | Concurrent clients for lab testing | CPU planning | RAM planning | Network planning |
|---|---:|---|---:|---|
| Proof of concept | 1–5 | Modern 8-core CPU class | 32 GB | 2.5GbE minimum lab link; 10GbE preferred |
| Small deployment | 5–20 | 8–12 modern cores | 64 GB | 10GbE server uplink |
| Medium deployment | 20–50 | 12–16 modern cores | 128 GB | 10GbE or faster; consider multiple server links after measurement |
| Large deployment | 50–100 | 16–24 modern cores | 128–256 GB | Multiple 10GbE links or 25GbE after topology testing |
| Scale evaluation | 100+ | Select from measured workload | Size from measured cache and service memory | 25GbE-class or higher network design, validated end to end |

These are starting points for lab planning only. Do not infer that a machine meeting one row is guaranteed to support the corresponding number of clients. CPU core count, RAM, and link speed are not substitutes for storage latency, write endurance, driver support, and failure testing.

## 3. Initial physical boot PoC

Use the Proof of Concept profile:
- Windows 11 Pro x64 server host.
- Modern multi-core CPU.
- 32 GB RAM.
- Dedicated SSD/NVMe device or isolated volume for disposable raw test image and overlay data.
- Wired 10GbE server link where available; 2.5GbE is acceptable for initial single-client boot-path validation.
- One UEFI x64 client with a wired PXE-capable 1GbE NIC or faster.
- A second client/NIC family before publishing a broad compatibility claim.
- Isolated switch/VLAN and local recovery media.

The first objective is boot correctness and recoverability, not maximum throughput.

## 4. Storage roles

| Role | Purpose | Planning guidance |
|---|---|---|
| Server OS | Windows and RustDisk services | Keep OS and service logs predictable; reserve free space for updates and diagnostics |
| Base images | Immutable shared operating-system images | Prefer SSD/NVMe; protect versions with checksums and access controls |
| Client overlays/write-back | Per-client writable blocks and journals | Use high-endurance SSD/NVMe; monitor free space, latency, temperature, and device health |
| Application/game data | Shared or managed application content | Size from installed content and read workload |
| RAM cache | Hot read data and metadata | Bound memory use; avoid starving the host OS and write path |
| Backup/export | Recoverable image and metadata copies | Keep recoverable copies separate from the active write path |

Separate these roles logically even when the first prototype uses one physical device. For production planning, prefer independent storage devices or pools for high-write overlays and base-image reads where the measured workload justifies it.

Multiple disks do not automatically provide redundancy. Define backup, mirroring/RAID, rebuild, and recovery behavior explicitly before describing any storage layout as resilient.

## 5. Storage device requirements

- Prefer SSD/NVMe with sustained write performance appropriate to concurrent client writes.
- Evaluate endurance using expected daily write volume and the device's rated endurance.
- Consider power-loss protection for devices holding acknowledged persistent writes.
- Monitor temperature, throttling, media errors, wear, and firmware.
- Avoid making a low-cost consumer SSD the only durable copy of high-volume persistent client data without endurance and power-loss testing.
- Keep sufficient free capacity for overlay growth, image maintenance, and recovery operations.
- Use GPT for modern high-capacity volumes and document filesystem/allocation settings used in benchmarks.

Do not prescribe specific vendors or models before device testing.

## 6. Network planning

Aggregate required server throughput depends on concurrent clients and the actual workload. Estimate it using measured per-client peak and sustained read/write rates, then add headroom for boot storms, retransmissions, management traffic, and bursts.

- Use wired Ethernet for initial client boot.
- Treat 1GbE as a compatibility/bring-up tier, not a high-density performance target.
- Use 2.5GbE client links when higher per-client throughput is required and supported end to end.
- Use 10GbE or faster server-side links for multi-client testing.
- Confirm that NIC, PCIe slot, switch port, transceiver, and cable each support the selected link speed.
- Measure each server NIC independently and in aggregate.
- Do not assume adding NICs automatically increases throughput; validate routing, hashing, RSS, queue distribution, and storage bottlenecks.
- Keep management traffic separate from storage traffic where practical.

## 7. Client compatibility profile

- Primary OS target: Windows 11 x64.
- Initial firmware target: UEFI x64.
- Use a wired Ethernet adapter with PXE support for first-stage boot.
- Record exact motherboard, firmware, NIC, NIC firmware, driver, and link speed.
- Wi-Fi is outside the initial network-boot target.
- Determine client CPU, memory, GPU, and application requirements from the installed workload; do not confuse game-performance sizing with network-boot requirements.

## 8. Capacity model and measurement

Before publishing a capacity tier, collect:
- Concurrent clients and boot-storm pattern.
- Image size, number of active image versions, and base-image cache working set.
- Per-client read/write throughput, IOPS, and latency distribution.
- Overlay growth per session and retained persistent data.
- CPU utilization, RAM use, storage queue depth, device latency, and network utilization.
- p50/p95/p99 boot and I/O latency.
- Behavior under full volume, device error, network interruption, process crash, and host restart.

At minimum, repeat each benchmark run and publish hardware, firmware, OS build, image version, workload, cache state, duration, repetitions, and raw results.

## 9. Capacity approval policy

A profile becomes supported only after:
1. The physical boot path passes on the exact client configuration.
2. Storage correctness and durability tests pass.
3. Concurrent-load tests pass at the stated client count.
4. Failure and recovery tests pass.
5. Performance and resource measurements are archived.
6. The compatibility matrix is updated with exact tested components.

Until then, all profiles remain provisional planning estimates.
