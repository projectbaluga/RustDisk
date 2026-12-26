# RustDisk server configuration

The `serve-loopback-config` command loads one server section and one or more
client sections. Each client is selected by the exact iSCSI `InitiatorName`
received during login and receives its own overlay and transaction journal.

## Example

Save this as `rustdisk-server.conf`:

```ini
[server]
target_name = iqn.2026-01.local.rustdisk:lab
port = 3260
max_recv_data_segment_length = 262144

[client]
initiator_name = iqn.2026-01.local.rustdisk:pc01
base_image = images/windows11.img
overlay = clients/pc01.overlay
journal = clients/pc01.journal
logical_block_size_bytes = 512
overlay_mode = persistent

[client]
initiator_name = iqn.2026-01.local.rustdisk:pc02
base_image = images/windows11.img
overlay = clients/pc02.overlay
journal = clients/pc02.journal
logical_block_size_bytes = 512
overlay_mode = disposable
```

Validate the configuration and base-image geometry before starting:

```text
rustdisk-server validate-config rustdisk-server.conf
```

Then start the service:

```text
rustdisk-server serve-loopback-config rustdisk-server.conf
```

Validation checks path conflicts, existing base images, logical-block geometry,
existing persistent overlay sizes, and stale files for disposable clients. It
does not replay journals or mutate storage; journal validation and recovery
occur when a client target is opened.

Relative image, overlay, and journal paths are resolved against the directory
containing the configuration file. The parent directories must already exist.
A shared base image is allowed. Every overlay and journal path must be unique,
and no mutable path may point to a configured base image.

## Settings

The `[server]` section is required and must appear once.

| Setting | Required | Default | Description |
|---|---:|---:|---|
| `target_name` | Yes | — | Target IQN advertised during login |
| `port` | No | `3260` | TCP port bound on IPv4 loopback |
| `max_recv_data_segment_length` | No | `262144` | Target receive segment limit, from 512 through 262144 bytes |

Add one or more `[client]` sections. Each section represents one initiator.

| Setting | Required | Default | Description |
|---|---:|---:|---|
| `initiator_name` | Yes | — | Exact initiator IQN allowed to use this disk |
| `base_image` | Yes | — | Shared read-only raw image |
| `overlay` | Yes | — | This client's writable overlay path |
| `journal` | Yes | — | This client's transaction journal path |
| `logical_block_size_bytes` | No | `512` | Logical block size exposed to the client |
| `overlay_mode` | No | `persistent` | `persistent` or `disposable` |

Settings are case-sensitive. Values are plain text, are trimmed, and are not
quoted or escaped. A line beginning with `#` is a comment. Unknown settings,
duplicate settings, duplicate initiator names, and conflicting storage paths
are rejected before the service starts.

## Client storage lifecycle

Persistent clients keep their overlay and journal across normal session close
and server restart. Journal recovery is performed when the client target is
opened again.

Disposable clients start with new overlay and journal paths and remove those
files when the target is closed normally. A process crash cannot run normal
cleanup; inspect and remove stale disposable files only after confirming the
server is stopped and the data is no longer needed.

A client's journal is held with an exclusive operating-system lock while its
target is open. This prevents a second simultaneous session from writing to
the same client overlay. Other clients can remain connected concurrently, up
to the service limit of 32 sessions.

## Security and current protocol limits

This command is a local development service only. It binds to `127.0.0.1`,
currently uses unauthenticated `AuthMethod=None`, and must not be exposed to a
LAN or the internet. CHAP, header/data digests, R2T/Data-Out write transfers,
DHCP/ProxyDHCP, TFTP/iPXE, and Windows diskless boot validation are not yet
implemented. A successful iSCSI login or block I/O test is not proof that
Windows can complete a diskless boot.
