# RustDisk Test Strategy

Version 1.0 | Initial baseline; tooling will be selected with the Rust workspace.

## Philosophy
RustDisk is boot and storage infrastructure. A happy-path demo is insufficient. Test concurrency, interruption, malformed input, and recovery. Use virtual initiators for repeatability, but physical hardware is mandatory for PXE, firmware, NIC, iBFT and Windows boot validation.

## Test layers

### Unit
LBA/length arithmetic; overflow/alignment; COW mapping; journal encode/decode; transaction validation; image-version pinning; cache keys/invalidation; authorization; DHCP/PXE parsing; iSCSI/SCSI parsing.

### Property-based
Random block operations compared to an in-memory reference device; randomized overlay resolution; transaction replay invariants; range arithmetic; encode/decode round trips.

### Integration
iSCSI discovery/login/session; target/LUN ACLs; raw image I/O; flush; persistent/disposable overlays; multi-client isolation; image pinning/promotion; API auth/audit.

### Protocol and fuzz
Malformed/truncated/oversized packets; invalid command sequences; timeout/reconnect; resource exhaustion; parser fuzz; interoperability with selected initiators.

### Physical hardware
PXE/UEFI; NIC firmware/driver; iPXE SAN and iBFT; full Windows remote boot; cold boot/reboot/link drop/server restart; multiple physical clients/switch paths.

### Fault injection
Terminate process before/after every journal stage; simulate short/failed writes and flush errors; exhaust overlay; corrupt journal/map; disconnect network during I/O; restart service/host; controlled storage-device failure.

### Performance and soak
Sequential/random I/O; block sizes/queue depths; cold/warm cache; 5/25/50/100-client profiles when lab permits; boot storms; minimum 72-hour soak before production RC. Track throughput, IOPS, p50/p95/p99, CPU, RAM, network, cache and errors.

## Data-integrity oracle
1. Generate deterministic workload and write log.
2. Record which writes were acknowledged as durable.
3. Trigger selected failure.
4. Restart and recover.
5. Read back affected ranges.
6. Compare with durability contract.
7. Verify base-image hash unchanged.
8. Verify no other client's data changed.

Distinguish a write merely received from a write acknowledged as durable.

## Release gates
- Prototype: block correctness, bounds, basic auth, repeatable physical boot experiment.
- MVP: multi-client isolation, persistent/disposable behavior, crash recovery, base immutability, physical Windows boot.
- Beta: cache coherence, repeatable benchmarks, security, backup/restore drills, broader hardware.
- Production: no unresolved critical/high integrity/security issue, 72-hour soak, upgrade/rollback/restore, published compatibility matrix and docs.

## Benchmark report fields
Date and software versions; server hardware/firmware/RAM/OS/power; storage model/firmware/filesystem/capacity; NIC/switch/cabling/VLAN/MTU; client hardware/driver; image/Windows build; cache state; workload/block size/queue depth/read-write ratio; client count and boot synchronization; duration/repetitions; p50/p95/p99, throughput, IOPS, CPU/RAM/network; errors/retransmits; recovery observations; limitations/deviations.
