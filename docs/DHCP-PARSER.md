# RustDisk DHCPv4 and PXE request parsing

This component currently parses request packets only. It does not bind a UDP socket, offer or assign IP addresses, send DHCP replies, select a PXE boot file, or start a ProxyDHCP service.

## Supported request format

The parser accepts bounded DHCPv4 BOOTREQUEST packets with the BOOTP fixed header and DHCP magic cookie. It validates packet length, opcode, hardware-address length, option lengths, and END markers. The current parser limit is 4096 bytes and it caps the decoded option count.

The RFC 2131 option-overload mechanism is supported. When option 52 appears in the primary options field, the parser decodes the overloaded `file` field first and `sname` field second. Nested option-overload declarations inside those fields are rejected. Duplicate options are preserved by the parser; consumers that require a singleton option reject duplicates rather than silently selecting one.

The request model exposes the transaction ID, flags, client/server/relay addresses, hardware address, and DHCP message type.

## PXE client identity

For vendor class option 60 beginning with `PXEClient`, the parser validates options 93, 94, and 97: a list of 16-bit architecture values (UEFI x86-64 is type 9), a three-byte UNDI network-interface identifier (initially interface type 1), and a type-0 16-byte machine GUID. The initial profile accepts BOOTP Ethernet hardware type 1 with a six-byte address.

The parser also decodes PXE suboptions encapsulated in DHCP option 43: discovery control (6), boot-server groups (8), menu entries (9), menu prompt (10), credential types (12), and boot item (71). Boot-server suboption 8 supports multiple server-type groups; a group with address count zero means any server of that type. The boot item is optional and defaults to server type 0 / layer 0. A credentials-request layer flag is detected, and a DHCPREQUEST credentials request must include credential-types suboption 12.

The MAC address and GUID help locate a configured client profile; neither is treated as a cryptographic authentication credential. Do not authorize remote-disk access from DHCP identity alone.

## Safety and limitations

The request parser and PXE Boot Server ACK encoder are pure functions; neither binds a socket, allocates an address, nor sends a packet. The ACK builder requires an already assigned client address, copies the client transaction and relay identity, clears ciaddr, places the existing client address in yiaddr, sets the configured TFTP next-server in siaddr, and emits the PXE ACK options plus a validated relative boot filename in the BOOTP file field and option 67. It rejects credentials requests until a separate authenticated integrity flow exists.

The next network layer must be ProxyDHCP-first so an existing DHCP server remains responsible for address leasing. A future UDP/4011 listener must verify the receiving endpoint before interpreting DHCPREQUEST/DHCPINFORM as PXE boot-server discovery, require an explicit interface address, match an allowlisted client profile, reject unsupported relayed requests until they are implemented, and apply rate/concurrency limits. Built-in DHCP for isolated labs is a separate feature and must never be enabled silently or bind to all interfaces by default.

The code still needs client-profile authorization, a bounded UDP/4011 listener, packet-level interoperability tests, and actual PXE-firmware tests. A generated ACK packet is not proof of boot-file transfer or Windows remote boot.

## Protocol references

- [RFC 2131 — Dynamic Host Configuration Protocol](https://www.rfc-editor.org/rfc/rfc2131)
- [RFC 4578 — DHCP Options for the Intel Preboot eXecution Environment (PXE)](https://www.rfc-editor.org/rfc/rfc4578)
- [iPXE SAN boot documentation](https://ipxe.org/sanboot)
