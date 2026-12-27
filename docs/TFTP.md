# RustDisk TFTP boot asset service

The `serve-tftp` command serves files from a dedicated boot-asset directory using TFTP read requests. It is a separate service from the iSCSI listener.

## Start

Run from an authorized Windows session or supported development host:

```powershell
rustdisk-server serve-tftp 192.168.10.2:69 .\boot-assets
```

The first argument is an explicit local unicast IPv4 address and UDP port. Do not use `0.0.0.0`, a broadcast/multicast address, or an address that is not assigned to the host. The asset root must already exist.

The optional fourth argument sets the maximum size of one served file in bytes. The default is 536,870,912 bytes (512 MiB):

```powershell
rustdisk-server serve-tftp 192.168.10.2:69 .\boot-assets 104857600
```

Stop the process with Ctrl+C.

## Current behavior and limits

- Read requests (RRQ) in `octet` mode are supported. Write requests (WRQ) are explicitly refused.
- Paths are relative to the canonical asset root. Parent traversal, absolute paths, Windows drive/alternate-stream syntax, and symlink escapes are rejected.
- Only regular files within the configured file-size limit are served.
- At most 32 transfer workers run at once.
- The service bounds request size, block size (8–1468 bytes), timeout (1–5 seconds), and retransmissions.
- The `blksize`, `timeout`, and `tsize=0` options are supported. TFTP option negotiation is deliberately limited to these values.
- Each transfer uses its own ephemeral UDP transfer port after the initial request.

## Network and asset safety

TFTP has no authentication or encryption. Run it only on a controlled lab/VLAN network and firewall the UDP listener to the intended PXE clients. Publish only non-secret boot artifacts; do not place credentials, private configuration, disk images, or client data in the asset root.

Keep boot artifacts reviewed and versioned. Verify iPXE/EFI artifact provenance and license obligations before distribution. Prefer immutable release directories and change the service's asset root deliberately when deploying a new boot-artifact set.

The service binds only to the explicit address passed on the command line, but that does not replace host firewall or network segmentation.

## Not implemented yet

This component does not provide DHCP, ProxyDHCP, PXE option selection, HTTP asset delivery, iPXE script generation, image/profile assignment, or any proof that Windows continues to boot after an iPXE SAN/iSCSI handoff.

The iSCSI service is separate and remains loopback-only. A working TFTP transfer does not imply iSCSI is reachable from a client, nor does an iPXE SAN login demonstrate Windows diskless-boot completion. Keep the physical Windows boot validation gate in the network-boot design.

See [Network Boot Design](NETWORK-BOOT-DESIGN.md) for the staged PXE, DHCP, iPXE, iSCSI, and Windows boot proof plan.
