# RustDisk Reference Hardware Profiles

**Version:** 0.1  
**Reference snapshot:** 2026-12-26  
**Source:** Public CCBoot Cloud Wiki.  
**Status:** Competitive reference only. These are not RustDisk-certified minimums or final purchasing recommendations.

## 1. Purpose

Use CCBoot's published hardware and network recommendations as the initial sizing reference for RustDisk engineering, lab profiles, and capacity planning. The project should not repeatedly ask its owner to restate hardware specifications already covered by the reference documentation.

The values below describe CCBoot recommendations/examples. RustDisk must independently benchmark its own implementation before turning these into supported capacity claims or minimum hardware requirements.

## 2. Server sizing references

CCBoot's general Server Requirements page provides this RAM table:

| Number of clients | General CCBoot RAM recommendation |
|---:|---:|
| 10–30 | 32 GB |
| 30–70 | 64 GB |
| 70–100 | 128 GB or more |

It also recommends Intel Core i5 or higher, a motherboard with 16 GB+ RAM support, 6–8 or more SATA ports, at least two NVMe slots, and a 10Gb network port.

CCBoot's specific Server Hardware Example page contains the following build examples:

| CCBoot profile | Example CPU | RAM example | Example storage/network |
|---|---|---:|---|
| 0–20 PCs (2025) | Intel Core i3-11100/12100 | 32 GB | 3 × 500 GB SATA SSD for OS/image/write-back; 2 TB SATA SSD for games; Intel X520-DA1 10Gb |
| 30–40 PCs (2024) | Intel Core i5-12400/13400 | 32 GB | 500 GB OS SSD; 500 GB image SSD; 2 × 500 GB NVMe write-back; 2 TB NVMe game disk; Intel X520-DA1 10Gb |
| 40–60 PCs (2025) | AMD Ryzen 5 7600 | 64–128 GB | 2 × 500 GB write-back SSD; 500 GB image SSD; 500 GB OS SSD; 2 TB NVMe game disk |
| 60–100 PCs (2025) | Intel Core i9-11900K | 128 GB | 3 × 1 TB NVMe write-back; 4 TB NVMe game disk; 1 TB OS SSD; 2 × Intel X550-T1 |
| 100–200 PCs (2025) | Intel Core i9-14900K | 128 GB | 3 × 1 TB NVMe write-back; 2 TB NVMe save-game disk; 4 TB NVMe online game disk; 1 TB OS SSD; optional SATA SSD pool |

**Important discrepancy:** The general CCBoot RAM table and its individual build examples do not perfectly align. For example, the general table says 30–70 clients: 64 GB, while its 30–40 PC example uses 32 GB. We preserve both as separate published references rather than inventing one exact CCBoot minimum.

RustDisk workload profiles for testing:
- Small lab: 5–20 clients
- Small deployment: 20–30 clients
- Medium deployment: 30–60 clients
- Large deployment: 60–100 clients
- Scale study: 100–200 clients

These are test classes, not guaranteed client counts. Test reports must state image workload, boot-storm pattern, read/write mix, cache state, storage model, and client behavior.

## 3. Network references

CCBoot's Server Network Requirements page recommends:
- Intel or Realtek server network adapters.
- 20–30 PCs: 3–5 Gbps aggregate server connectivity (examples: five 1Gb ports or two 2.5Gb ports).
- 30 or more PCs: a 10Gb server port.
- Install a 10Gb adapter in a suitable high-bandwidth PCIe slot.
- CAT6 for best performance; CAT5e may be used for smaller 10–20 PC deployments.
- Managed or unmanaged switches depending on operational needs.
- PCIe Ethernet cards instead of older PCI cards when adding NICs.

Its separate Network of 2.5GB and 10gb article recommends 10Gb ports on both server and switch, 2.5Gb client ports, and notes two 10Gb server ports may benefit deployments above 50 PCs.

The 2025 server hardware example uses a 10Gb Intel X520-DA1 even for its 0–20 PC profile. Therefore, examples are build recommendations, not a strict scale formula.

### RustDisk initial network profiles

| Test class | Reference server connectivity | Client NIC reference | Notes |
|---|---|---|---|
| 5–20 | 1Gb minimum lab baseline; 10Gb reference build | 1GbE | Dedicated test switch/VLAN |
| 20–30 | 3–5Gb aggregate or 10Gb uplink | 1GbE or 2.5GbE | Avoid oversubscription |
| 30–50 | 10GbE | 1GbE or 2.5GbE | Measure boot-storm tail latency |
| 50–100 | 10GbE; evaluate dual 10GbE | 1GbE or 2.5GbE | Consider separate storage/management paths |
| 100–200 | 2 × 10GbE or higher as measured | 1GbE or 2.5GbE | Multi-NIC/multi-server study |

These are proposed lab profiles, not RustDisk capacity guarantees. Verify NIC driver support on Windows 11 Pro. Do not assume every X520/X550 model and driver combination is supported on every OS build.

### Client network requirements

CCBoot documents:
- PXE 2.x-compatible network adapter.
- Wired 1GbE as recommended baseline; 100Mb is discouraged.
- Intel and Realtek NIC examples are recommended.
- Wi-Fi boot is not supported by its documented client requirements.
- Some older/low-cost NIC families may be unstable.

RustDisk policy:
- Require wired PXE-capable Ethernet for initial diskless boot.
- Treat 1GbE as compatibility baseline and 2.5GbE as a performance option.
- Validate exact UEFI PXE/UNDI or iPXE driver path per supported NIC.
- Do not hard-code vendor exclusions solely from CCBoot's historical support experience; maintain a tested RustDisk NIC matrix.
- Wi-Fi is not an initial boot transport target.

## 4. Storage layout references

CCBoot separates server storage roles:

| Role | CCBoot published guidance | RustDisk architectural mapping |
|---|---|---|
| Server OS | 500 GB+ SSD in current requirements/example guidance | OS/application volume |
| Image disk | 512 GB+ SSD | Base image and immutable image versions |
| Write-back disk | Two or more 512 GB+ SSD/NVMe devices are recommended | Overlay/write-back pool |
| Game disk | 2 TB+ SSD/NVMe | Shared game/data pool |
| RAM cache | Configured by disk role and server resources | Bounded memory cache |
| SSD cache | Configured for supported disk roles | Optional cache tier after coherence/durability validation |

CCBoot says game disks larger than 2 TB should use GPT and generally recommends GPT rather than MBR. It also advises against low-quality SSDs for write-back and primary storage because device failure/corruption may affect clients.

### RustDisk design interpretation

- Keep the operating system and active virtual-disk data logically separate.
- Provide configurable storage pools for base images, overlays/write-back, shared data/game disks, and cache.
- Do not require fixed drive letters or fixed physical disk count.
- A development lab may begin on fewer physical devices, with an explicit warning that this is not representative of production isolation or performance.
- Prefer high-endurance SSD/NVMe for persistent write-back.
- Add SMART/health, free-space, latency, wear, and error telemetry.
- Use GPT for modern high-capacity data volumes; document filesystem support after Windows host-I/O testing.
- Do not promise redundancy merely because multiple disks exist. Define mirror/stripe/parity behavior and test recovery.

Exact Samsung models in CCBoot examples are illustrative, not RustDisk minimum hardware. Endurance, sustained write performance, thermal behavior, firmware, and power-loss protection matter.

## 5. Client hardware references

CCBoot's general client requirements page asks for a PXE 2.x-compatible Ethernet adapter, recommends wired 1GbE or faster, lists Intel and Realtek NIC examples, and says Wi-Fi is not supported in its documented diskless boot path.

Its 2025 Client Hardware Example page lists gaming performance examples with:
- Intel Core i5-14600KF, RTX 4060, 32 GB RAM;
- Intel Core i7-14700KF, RTX 4070, 32 GB RAM;
- Intel Core i9-14900KF, RTX 4080, 32 GB RAM.

Those CPU/GPU examples are gaming/FPS configurations, **not diskless boot minimums**. The older client page's 512 MB minimum and 2–4 GB examples are legacy values and must not be copied as Windows 11 RustDisk recommendations.

RustDisk should separate:
1. Boot compatibility minimums (firmware, PXE-capable NIC, RAM required by selected OS).
2. Windows 11 client OS requirements.
3. Gaming/application performance requirements (CPU, RAM, GPU).
4. Client cache budget, which reduces memory available to applications.

Exact Windows 11 client minimum/recommended RAM must follow Microsoft's OS requirements and the actual application workload, not old Windows XP/Windows 7-era CCBoot values.

## 6. Operational notes

- CCBoot warns that antivirus can increase server disk activity. RustDisk should not simply tell users to disable endpoint protection. Test supported security software and document narrowly scoped exclusions for active image/overlay data only where necessary.
- CCBoot warns about DHCP conflicts. RustDisk should prefer ProxyDHCP when an external DHCP server exists and make built-in DHCP opt-in, interface-bound, and safety-checked.
- Image, write-back, and game data have different I/O patterns. RustDisk should expose separate storage pools and per-role performance metrics.
- Multiple NICs do not automatically scale linearly. Test throughput, CPU, IRQ/queue behavior, and switch topology.

## 7. RustDisk usage

Use these reference profiles for:
- Storage pool roles and suggested layouts
- Network topology and interface binding
- Capacity planning and resource alerts
- Tests at 5/20/30/50/100/200 clients
- Boot-storm/cache benchmarks
- Hardware compatibility test matrix

Do not use CCBoot numbers as RustDisk guarantees. RustDisk publishes its own requirements only after equivalent tests pass.

## 8. Source references

- CCBoot wiki index: https://www.ccboot.com/wikis.htm
- Server requirements: https://www.ccboot.com/wikis-server-requirements.htm
- Server network requirements: https://www.ccboot.com/wikis-server-network-requirements.htm
- Server hardware example: https://www.ccboot.com/wikis-server-hardware-example.htm
- Client requirements: https://www.ccboot.com/wikis-client-requirements.htm
- Client hardware example: https://www.ccboot.com/wikis-client-hardware-example.htm
- Network of 2.5Gb and 10Gb: https://www.ccboot.com/wikis-network-of-2.5gb-and-10gb.htm
- SSD and M.2 suggestions: https://www.ccboot.com/wikis-ssd-and-m2-suggestions.htm
- Configure disks: https://www.ccboot.com/wikis-configure-disks.htm
