# RustDisk DHCPv4 and PXE request parsing

This component currently parses request packets only. It does not bind a UDP socket, offer or assign IP addresses, send DHCP replies, select a PXE boot file, or start a ProxyDHCP service.

## Supported request format

The parser accepts bounded DHCPv4 BOOTREQUEST packets with the BOOTP fixed header and DHCP magic cookie. It validates packet length, opcode, hardware-address length, option lengths, and END markers. The current parser limit is 4096 bytes and it caps the decoded option count.

The RFC 2131 option-overload mechanism is supported. When option 52 appears in the primary options field, the parser decodes the overloaded `file` field first and `sname` field second. Nested option-overload declarations inside those fields are rejected. Duplicate options are preserved by the parser; consumers that require a singleton option reject duplicates rather than silently selecting one.

The request model exposes the transaction ID, flags, client/server/relay addresses, hardware address, and DHCP message type.

## PXE client identity

For vendor class option 60 beginning with `PXEClient`, the initial profile parser validates:

- Option 93: one or more 16-bit client architecture values. UEFI x86-64 is architecture type 9.
- Option 94: a three-byte UNDI network-interface identifier. The initial implementation accepts interface type 1 and records its major/minor revision.
- Option 97: a type-0 client machine identifier containing a 16-byte GUID.
- BOOTP hardware type 1 with a six-byte Ethernet address.

The MAC address and GUID help locate a configured client profile; neither is treated as a cryptographic authentication credential. Do not authorize remote-disk access from DHCP identity alone.

## Safety and limitations

This is a pure parser and has no network side effects. It does not run a DHCP server, allocate leases, answer PXE discovery, or open UDP/67 or UDP/4011.

The next network layer must be designed as ProxyDHCP-first so an existing DHCP server remains responsible for address leasing. It must define explicit deployment modes, boot-service discovery, option 43 behavior, transaction/relay handling, and an interface allowlist before a listener is exposed. Built-in DHCP for isolated labs is a separate feature and must never be enabled silently or bind to all interfaces by default.

The service still needs client-profile authorization, rate/concurrency bounds, packet-level integration tests, and actual PXE-firmware interoperability tests. A parsed PXE request is not proof of boot-file transfer or Windows remote boot.

## Protocol references

- [RFC 2131 — Dynamic Host Configuration Protocol](https://www.rfc-editor.org/rfc/rfc2131)
- [RFC 4578 — DHCP Options for the Intel Preboot eXecution Environment (PXE)](https://www.rfc-editor.org/rfc/rfc4578)
- [iPXE SAN boot documentation](https://ipxe.org/sanboot)
