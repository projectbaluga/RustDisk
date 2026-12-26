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
authentication = chap
require_mutual_chap = no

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
| `authentication` | No | `none` | `none` (development-only) or `chap` (Windows Credential Manager-backed CHAP-MD5) |
| `require_mutual_chap` | No | `no` | `yes` requires a separately provisioned target-side secret; valid only with `authentication = chap` |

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

## CHAP provisioning

Credentials are never stored in this file. On Windows, provision one unique
128-bit secret for every target/initiator pair from an elevated or otherwise
authorized local session running as the same Windows account that will run
RustDisk:

```powershell
rustdisk-server chap-provision-initiator iqn.2026-01.local.rustdisk:lab iqn.2026-01.local.rustdisk:pc01
```

The command stores the credential in that user's Windows Credential Manager
and prints the secret once in `0x` hexadecimal format. Enter it into the
initiator's CHAP secret field through a secure local session. Do not copy it
into this config file, scripts, shell history, tickets, or logs.

For mutual CHAP, create a distinct target-side secret:

```powershell
rustdisk-server chap-provision-target iqn.2026-01.local.rustdisk:lab
```

Configure that one-time value as the initiator's target-authentication secret,
then set `require_mutual_chap = yes`. The initiator-side and target-side
secrets must be different. Credential Manager access is scoped to the Windows
user running the process; the service must run under the same account that
owns the provisioned credentials. Use `validate-config` before starting the
listener to verify that every required credential exists.

## Security and current protocol limits

This is a local development service only. All listeners bind to `127.0.0.1`
and must not be exposed to a LAN or the internet. The default
`authentication = none` mode is unauthenticated and for development only.
CHAP authenticates an initiator but does not encrypt iSCSI traffic. Header/data
digests, task management, full session recovery, target/LUN ACL enforcement,
DHCP/ProxyDHCP, TFTP/iPXE, Windows service installation, and physical Windows
diskless-boot validation remain incomplete. A successful iSCSI login or block
I/O test is not proof that Windows can complete a diskless boot. Do not change
the listener binding to a non-loopback interface until network ACLs, protected
credential lifecycle, digest policy, management-plane security, and an
independent initiator interoperability review are complete.
