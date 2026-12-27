//! Bounded DHCPv4/BOOTP request parsing and PXE client identity extraction.
//!
//! This module does not bind UDP sockets, allocate addresses, or send DHCP
//! replies. It parses a single bounded request so packet validation can be
//! tested independently before a ProxyDHCP listener is introduced.
//!
//! DHCP packet layout and option overload handling follow RFC 2131.
//! PXE client options 93, 94, and 97 follow RFC 4578.

use std::collections::BTreeMap;
use std::fmt;
use std::net::Ipv4Addr;

const DHCP_FIXED_HEADER_BYTES: usize = 236;
const DHCP_OPTIONS_OFFSET: usize = 240;
const DHCP_MAGIC_COOKIE: [u8; 4] = [99, 130, 83, 99];
const MAX_DHCP_PACKET_BYTES: usize = 4096;
const MAX_DHCP_OPTION_COUNT: usize = 1024;

const OPTION_PAD: u8 = 0;
const OPTION_OVERLOAD: u8 = 52;
const OPTION_MESSAGE_TYPE: u8 = 53;
const OPTION_VENDOR_CLASS_IDENTIFIER: u8 = 60;
const OPTION_PXE_CLIENT_ARCHITECTURE: u8 = 93;
const OPTION_PXE_CLIENT_NETWORK_INTERFACE: u8 = 94;
const OPTION_PXE_CLIENT_MACHINE_IDENTIFIER: u8 = 97;
const OPTION_END: u8 = 255;

const OPTION_OVERLOAD_FILE: u8 = 1;
const OPTION_OVERLOAD_SNAME: u8 = 2;

pub const PXE_ARCHITECTURE_INTEL_X86_PC: u16 = 0;
pub const PXE_ARCHITECTURE_EFI_X86_64: u16 = 9;
pub const PXE_NETWORK_INTERFACE_UNDI: u8 = 1;

/// DHCPv4 message types carried by option 53.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DhcpMessageType {
    Discover,
    Offer,
    Request,
    Decline,
    Ack,
    Nak,
    Release,
    Inform,
    Other(u8),
}

impl DhcpMessageType {
    fn from_wire(value: u8) -> Self {
        match value {
            1 => Self::Discover,
            2 => Self::Offer,
            3 => Self::Request,
            4 => Self::Decline,
            5 => Self::Ack,
            6 => Self::Nak,
            7 => Self::Release,
            8 => Self::Inform,
            other => Self::Other(other),
        }
    }
}

/// Errors returned when parsing a DHCP packet or PXE identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DhcpError {
    PacketTooShort,
    PacketTooLarge,
    NotBootRequest,
    InvalidHardwareAddressLength,
    InvalidMagicCookie,
    MissingEndOption,
    TruncatedOption,
    InvalidOptionPadding,
    TooManyOptions,
    DuplicateOption(u8),
    InvalidOptionOverload,
    MissingMessageType,
    InvalidOptionLength(u8),
    MissingPxeOption(u8),
    InvalidPxeArchitecture,
    UnsupportedHardwareType,
    UnsupportedNetworkInterface(u8),
    InvalidPxeMachineIdentifier,
}

impl fmt::Display for DhcpError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PacketTooShort => {
                formatter.write_str("DHCP packet is shorter than its fixed header and cookie")
            }
            Self::PacketTooLarge => {
                formatter.write_str("DHCP packet exceeds the configured parser limit")
            }
            Self::NotBootRequest => {
                formatter.write_str("DHCP parser expected a BOOTREQUEST packet")
            }
            Self::InvalidHardwareAddressLength => {
                formatter.write_str("DHCP hardware address length is outside 1..=16")
            }
            Self::InvalidMagicCookie => formatter.write_str("DHCP magic cookie is invalid"),
            Self::MissingEndOption => {
                formatter.write_str("DHCP option field is missing its END marker")
            }
            Self::TruncatedOption => {
                formatter.write_str("DHCP option length extends beyond its option field")
            }
            Self::InvalidOptionPadding => {
                formatter.write_str("non-PAD data follows the DHCP END marker")
            }
            Self::TooManyOptions => formatter.write_str("DHCP packet contains too many options"),
            Self::DuplicateOption(code) => {
                write!(formatter, "DHCP option {code} appears more than once")
            }
            Self::InvalidOptionOverload => formatter.write_str(
                "DHCP option overload is malformed or appears in an overloaded field",
            ),
            Self::MissingMessageType => {
                formatter.write_str("DHCP request is missing message type option 53")
            }
            Self::InvalidOptionLength(code) => {
                write!(formatter, "DHCP option {code} has an invalid length")
            }
            Self::MissingPxeOption(code) => {
                write!(formatter, "PXE client is missing required option {code}")
            }
            Self::InvalidPxeArchitecture => formatter.write_str(
                "PXE architecture option 93 must contain one or more 16-bit values",
            ),
            Self::UnsupportedHardwareType => formatter.write_str(
                "initial PXE profile supports Ethernet hardware addresses of six bytes",
            ),
            Self::UnsupportedNetworkInterface(value) => {
                write!(formatter, "PXE network interface type {value} is not supported")
            }
            Self::InvalidPxeMachineIdentifier => formatter.write_str(
                "PXE machine identifier option 97 is not a supported 16-byte GUID",
            ),
        }
    }
}

impl std::error::Error for DhcpError {}

/// A validated BOOTREQUEST/DHCPv4 packet with its options fully decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DhcpV4Request {
    pub hardware_type: u8,
    pub hardware_address_length: u8,
    pub transaction_id: u32,
    pub seconds_elapsed: u16,
    pub flags: u16,
    pub client_ip_address: Ipv4Addr,
    pub your_ip_address: Ipv4Addr,
    pub server_ip_address: Ipv4Addr,
    pub relay_agent_ip_address: Ipv4Addr,
    client_hardware_address: [u8; 16],
    options: BTreeMap<u8, Vec<Vec<u8>>>,
}

impl DhcpV4Request {
    /// Parses one bounded DHCPv4 BOOTREQUEST packet.
    ///
    /// The primary options field must contain an END marker. Option overload
    /// fields are parsed in the RFC 2131 order: file, then sname.
    pub fn parse(packet: &[u8]) -> Result<Self, DhcpError> {
        if packet.len() < DHCP_OPTIONS_OFFSET {
            return Err(DhcpError::PacketTooShort);
        }
        if packet.len() > MAX_DHCP_PACKET_BYTES {
            return Err(DhcpError::PacketTooLarge);
        }
        if packet[0] != 1 {
            return Err(DhcpError::NotBootRequest);
        }

        let hardware_address_length = packet[2];
        if !(1..=16).contains(&hardware_address_length) {
            return Err(DhcpError::InvalidHardwareAddressLength);
        }
        if packet[DHCP_FIXED_HEADER_BYTES..DHCP_OPTIONS_OFFSET] != DHCP_MAGIC_COOKIE[..] {
            return Err(DhcpError::InvalidMagicCookie);
        }

        let primary_options = parse_option_field(&packet[DHCP_OPTIONS_OFFSET..])?;
        let overload = parse_option_overload(&primary_options)?;

        let mut options = BTreeMap::new();
        let mut option_count = 0;
        append_options(&mut options, &mut option_count, primary_options)?;

        if overload & OPTION_OVERLOAD_FILE != 0 {
            let file_options = parse_option_field(&packet[108..236])?;
            if file_options.iter().any(|(code, _)| *code == OPTION_OVERLOAD) {
                return Err(DhcpError::InvalidOptionOverload);
            }
            append_options(&mut options, &mut option_count, file_options)?;
        }

        if overload & OPTION_OVERLOAD_SNAME != 0 {
            let sname_options = parse_option_field(&packet[44..108])?;
            if sname_options.iter().any(|(code, _)| *code == OPTION_OVERLOAD) {
                return Err(DhcpError::InvalidOptionOverload);
            }
            append_options(&mut options, &mut option_count, sname_options)?;
        }

        let mut client_hardware_address = [0_u8; 16];
        client_hardware_address.copy_from_slice(&packet[28..44]);

        let request = Self {
            hardware_type: packet[1],
            hardware_address_length,
            transaction_id: u32::from_be_bytes(packet[4..8].try_into().expect("fixed DHCP field")),
            seconds_elapsed: u16::from_be_bytes(
                packet[8..10].try_into().expect("fixed DHCP field"),
            ),
            flags: u16::from_be_bytes(packet[10..12].try_into().expect("fixed DHCP field")),
            client_ip_address: Ipv4Addr::new(packet[12], packet[13], packet[14], packet[15]),
            your_ip_address: Ipv4Addr::new(packet[16], packet[17], packet[18], packet[19]),
            server_ip_address: Ipv4Addr::new(packet[20], packet[21], packet[22], packet[23]),
            relay_agent_ip_address: Ipv4Addr::new(
                packet[24],
                packet[25],
                packet[26],
                packet[27],
            ),
            client_hardware_address,
            options,
        };

        // Every DHCP message carries exactly one valid message-type option.
        let _ = request.message_type()?;
        Ok(request)
    }

    /// Returns the DHCP message type from option 53.
    pub fn message_type(&self) -> Result<DhcpMessageType, DhcpError> {
        let value = self
            .unique_option(OPTION_MESSAGE_TYPE)?
            .ok_or(DhcpError::MissingMessageType)?;
        if value.len() != 1 {
            return Err(DhcpError::InvalidOptionLength(OPTION_MESSAGE_TYPE));
        }
        Ok(DhcpMessageType::from_wire(value[0]))
    }

    /// Returns the active hardware address bytes indicated by hlen.
    #[must_use]
    pub fn client_hardware_address(&self) -> &[u8] {
        &self.client_hardware_address[..usize::from(self.hardware_address_length)]
    }

    /// Returns all payload instances for an option without concatenating them.
    #[must_use]
    pub fn option_values(&self, code: u8) -> Option<&[Vec<u8>]> {
        self.options.get(&code).map(Vec::as_slice)
    }

    /// Returns the option 60 vendor-class identifier, if present.
    pub fn vendor_class_identifier(&self) -> Result<Option<&[u8]>, DhcpError> {
        self.unique_option(OPTION_VENDOR_CLASS_IDENTIFIER)
    }

    /// Decodes mandatory PXE identity fields from a PXEClient vendor class.
    ///
    /// The initial RustDisk PXE profile supports Ethernet/6-byte hardware
    /// addresses and UNDI network interface identifiers. MAC addresses are
    /// locators only; they are not treated as authentication credentials.
    pub fn pxe_client_identity(&self) -> Result<Option<PxeClientIdentity>, DhcpError> {
        let Some(vendor_class) = self.vendor_class_identifier()? else {
            return Ok(None);
        };
        if !vendor_class.starts_with(b"PXEClient") {
            return Ok(None);
        }

        if self.hardware_type != 1 || self.hardware_address_length != 6 {
            return Err(DhcpError::UnsupportedHardwareType);
        }

        let architecture_data = self
            .unique_option(OPTION_PXE_CLIENT_ARCHITECTURE)?
            .ok_or(DhcpError::MissingPxeOption(
                OPTION_PXE_CLIENT_ARCHITECTURE,
            ))?;
        if architecture_data.is_empty() || architecture_data.len() % 2 != 0 {
            return Err(DhcpError::InvalidPxeArchitecture);
        }
        let architecture_types = architecture_data
            .chunks_exact(2)
            .map(|bytes| u16::from_be_bytes([bytes[0], bytes[1]]))
            .collect();

        let interface_data = self
            .unique_option(OPTION_PXE_CLIENT_NETWORK_INTERFACE)?
            .ok_or(DhcpError::MissingPxeOption(
                OPTION_PXE_CLIENT_NETWORK_INTERFACE,
            ))?;
        if interface_data.len() != 3 {
            return Err(DhcpError::InvalidOptionLength(
                OPTION_PXE_CLIENT_NETWORK_INTERFACE,
            ));
        }
        if interface_data[0] != PXE_NETWORK_INTERFACE_UNDI {
            return Err(DhcpError::UnsupportedNetworkInterface(
                interface_data[0],
            ));
        }

        let guid_data = self
            .unique_option(OPTION_PXE_CLIENT_MACHINE_IDENTIFIER)?
            .ok_or(DhcpError::MissingPxeOption(
                OPTION_PXE_CLIENT_MACHINE_IDENTIFIER,
            ))?;
        if guid_data.len() != 17 || guid_data[0] != 0 {
            return Err(DhcpError::InvalidPxeMachineIdentifier);
        }
        let machine_guid: [u8; 16] = guid_data[1..]
            .try_into()
            .map_err(|_| DhcpError::InvalidPxeMachineIdentifier)?;

        let mut hardware_address = [0_u8; 6];
        hardware_address.copy_from_slice(&self.client_hardware_address[..6]);

        Ok(Some(PxeClientIdentity {
            hardware_address,
            machine_guid,
            architecture_types,
            network_interface: PxeNetworkInterfaceId {
                interface_type: interface_data[0],
                major_revision: interface_data[1],
                minor_revision: interface_data[2],
            },
        }))
    }

    fn unique_option(&self, code: u8) -> Result<Option<&[u8]>, DhcpError> {
        match self.options.get(&code) {
            None => Ok(None),
            Some(values) if values.len() == 1 => Ok(Some(values[0].as_slice())),
            Some(_) => Err(DhcpError::DuplicateOption(code)),
        }
    }
}

/// PXE client fields used to select a boot profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PxeClientIdentity {
    pub hardware_address: [u8; 6],
    pub machine_guid: [u8; 16],
    pub architecture_types: Vec<u16>,
    pub network_interface: PxeNetworkInterfaceId,
}

impl PxeClientIdentity {
    /// Returns whether the client advertised UEFI x86-64 architecture type 9.
    #[must_use]
    pub fn supports_efi_x86_64(&self) -> bool {
        self.architecture_types
            .contains(&PXE_ARCHITECTURE_EFI_X86_64)
    }
}

/// PXE client network interface identifier from option 94.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PxeNetworkInterfaceId {
    pub interface_type: u8,
    pub major_revision: u8,
    pub minor_revision: u8,
}

fn parse_option_field(field: &[u8]) -> Result<Vec<(u8, Vec<u8>)>, DhcpError> {
    let mut options = Vec::new();
    let mut cursor = 0;
    let mut found_end = false;

    while cursor < field.len() {
        let code = field[cursor];
        cursor += 1;

        match code {
            OPTION_PAD => continue,
            OPTION_END => {
                found_end = true;
                if field[cursor..].iter().any(|byte| *byte != OPTION_PAD) {
                    return Err(DhcpError::InvalidOptionPadding);
                }
                break;
            }
            _ => {
                if cursor >= field.len() {
                    return Err(DhcpError::TruncatedOption);
                }
                let value_length = usize::from(field[cursor]);
                cursor += 1;
                let value_end = cursor
                    .checked_add(value_length)
                    .ok_or(DhcpError::TruncatedOption)?;
                if value_end > field.len() {
                    return Err(DhcpError::TruncatedOption);
                }
                options.push((code, field[cursor..value_end].to_vec()));
                cursor = value_end;
            }
        }
    }

    if !found_end {
        return Err(DhcpError::MissingEndOption);
    }
    Ok(options)
}

fn parse_option_overload(options: &[(u8, Vec<u8>)]) -> Result<u8, DhcpError> {
    let mut overload = None;
    for (code, value) in options {
        if *code != OPTION_OVERLOAD {
            continue;
        }
        if overload.is_some() || value.len() != 1 || !(1..=3).contains(&value[0]) {
            return Err(DhcpError::InvalidOptionOverload);
        }
        overload = Some(value[0]);
    }
    Ok(overload.unwrap_or(0))
}

fn append_options(
    destination: &mut BTreeMap<u8, Vec<Vec<u8>>>,
    option_count: &mut usize,
    source: Vec<(u8, Vec<u8>)>,
) -> Result<(), DhcpError> {
    for (code, value) in source {
        *option_count += 1;
        if *option_count > MAX_DHCP_OPTION_COUNT {
            return Err(DhcpError::TooManyOptions);
        }
        destination.entry(code).or_default().push(value);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        DHCP_MAGIC_COOKIE, DhcpError, DhcpMessageType, DhcpV4Request, OPTION_END,
        PxeNetworkInterfaceId,
    };
    use std::net::Ipv4Addr;

    fn build_request(options: &[(u8, &[u8])]) -> Vec<u8> {
        let mut packet = vec![0_u8; 240];
        packet[0] = 1;
        packet[1] = 1;
        packet[2] = 6;
        packet[4..8].copy_from_slice(&0x1234_5678_u32.to_be_bytes());
        packet[10..12].copy_from_slice(&0x8000_u16.to_be_bytes());
        packet[28..34].copy_from_slice(&[0x02, 0x00, 0x00, 0x00, 0x00, 0x01]);
        packet[236..240].copy_from_slice(&DHCP_MAGIC_COOKIE);

        for (code, value) in options {
            packet.push(*code);
            packet.push(u8::try_from(value.len()).expect("test option fits in one byte"));
            packet.extend_from_slice(value);
        }
        packet.push(OPTION_END);
        packet
    }

    fn pxe_options() -> Vec<(u8, Vec<u8>)> {
        let machine_guid = [
            0x10, 0x21, 0x32, 0x43, 0x54, 0x65, 0x76, 0x87, 0x98, 0xA9, 0xBA, 0xCB, 0xDC, 0xED,
            0xFE, 0x0F,
        ];
        let mut identifier = vec![0];
        identifier.extend_from_slice(&machine_guid);

        vec![
            (53, vec![1]),
            (60, b"PXEClient:Arch:00009:UNDI:003016".to_vec()),
            (93, vec![0, 9, 0, 0]),
            (94, vec![1, 3, 16]),
            (97, identifier),
        ]
    }

    fn encode_options(options: &[(u8, &[u8])]) -> Vec<u8> {
        let mut field = Vec::new();
        for (code, value) in options {
            field.push(*code);
            field.push(u8::try_from(value.len()).expect("test option fits in one byte"));
            field.extend_from_slice(value);
        }
        field.push(OPTION_END);
        field
    }

    #[test]
    fn parses_boot_request_header_and_dhcp_message_type() {
        let packet = build_request(&[(53, &[1])]);
        let request = DhcpV4Request::parse(&packet).expect("valid DHCP discover");
        assert_eq!(request.message_type(), Ok(DhcpMessageType::Discover));
        assert_eq!(request.transaction_id, 0x1234_5678);
        assert_eq!(request.flags, 0x8000);
        assert_eq!(request.client_hardware_address(), &[0x02, 0, 0, 0, 0, 1]);
    }

    #[test]
    fn extracts_pxe_guid_mac_architecture_and_undi_revision() {
        let options = pxe_options();
        let borrowed = options
            .iter()
            .map(|(code, value)| (*code, value.as_slice()))
            .collect::<Vec<_>>();
        let packet = build_request(&borrowed);
        let request = DhcpV4Request::parse(&packet).expect("valid PXE discover");
        let identity = request
            .pxe_client_identity()
            .expect("valid PXE identity")
            .expect("PXE client");

        assert_eq!(identity.hardware_address, [0x02, 0, 0, 0, 0, 1]);
        assert_eq!(
            identity.machine_guid,
            [
                0x10, 0x21, 0x32, 0x43, 0x54, 0x65, 0x76, 0x87, 0x98, 0xA9, 0xBA, 0xCB, 0xDC,
                0xED, 0xFE, 0x0F,
            ]
        );
        assert!(identity.supports_efi_x86_64());
        assert_eq!(
            identity.network_interface,
            PxeNetworkInterfaceId {
                interface_type: 1,
                major_revision: 3,
                minor_revision: 16,
            }
        );
    }

    #[test]
    fn parses_file_field_option_overload_for_pxe_identity() {
        let mut packet = build_request(&[
            (53, &[1]),
            (60, b"PXEClient:Arch:00009:UNDI:003016"),
            (52, &[1]),
        ]);
        let overloaded = encode_options(&[
            (93, &[0, 9]),
            (94, &[1, 3, 16]),
            (
                97,
                &[
                    0, 0x10, 0x21, 0x32, 0x43, 0x54, 0x65, 0x76, 0x87, 0x98, 0xA9, 0xBA, 0xCB,
                    0xDC, 0xED, 0xFE, 0x0F,
                ],
            ),
        ]);
        packet[108..108 + overloaded.len()].copy_from_slice(&overloaded);

        let request = DhcpV4Request::parse(&packet).expect("valid overloaded PXE request");
        let identity = request
            .pxe_client_identity()
            .expect("valid PXE identity")
            .expect("PXE client");
        assert!(identity.supports_efi_x86_64());
    }

    #[test]
    fn ignores_non_pxe_vendor_classes() {
        let packet = build_request(&[(53, &[1]), (60, b"MSFT 5.0")]);
        let request = DhcpV4Request::parse(&packet).expect("valid DHCP request");
        assert_eq!(request.pxe_client_identity(), Ok(None));
    }

    #[test]
    fn rejects_missing_end_truncated_fields_and_invalid_cookie() {
        let mut missing_end = build_request(&[(53, &[1])]);
        missing_end.pop();
        assert_eq!(
            DhcpV4Request::parse(&missing_end),
            Err(DhcpError::MissingEndOption)
        );

        let mut truncated = build_request(&[(53, &[1])]);
        truncated.pop();
        truncated.extend_from_slice(&[93, 2, 0]);
        assert_eq!(
            DhcpV4Request::parse(&truncated),
            Err(DhcpError::TruncatedOption)
        );

        let mut bad_cookie = build_request(&[(53, &[1])]);
        bad_cookie[236] = 0;
        assert_eq!(
            DhcpV4Request::parse(&bad_cookie),
            Err(DhcpError::InvalidMagicCookie)
        );
        assert_eq!(
            DhcpV4Request::parse(&[0_u8; 239]),
            Err(DhcpError::PacketTooShort)
        );
    }

    #[test]
    fn rejects_oversized_packets_and_non_request_opcodes() {
        assert_eq!(
            DhcpV4Request::parse(&vec![0_u8; 4097]),
            Err(DhcpError::PacketTooLarge)
        );
        let mut packet = build_request(&[(53, &[1])]);
        packet[0] = 2;
        assert_eq!(
            DhcpV4Request::parse(&packet),
            Err(DhcpError::NotBootRequest)
        );
    }

    #[test]
    fn rejects_duplicate_message_type_and_invalid_option_overload() {
        let duplicate = build_request(&[(53, &[1]), (53, &[1])]);
        assert_eq!(
            DhcpV4Request::parse(&duplicate),
            Err(DhcpError::DuplicateOption(53))
        );

        let bad_overload = build_request(&[(53, &[1]), (52, &[4])]);
        assert_eq!(
            DhcpV4Request::parse(&bad_overload),
            Err(DhcpError::InvalidOptionOverload)
        );

        let duplicate_overload = build_request(&[(53, &[1]), (52, &[1]), (52, &[2])]);
        assert_eq!(
            DhcpV4Request::parse(&duplicate_overload),
            Err(DhcpError::InvalidOptionOverload)
        );
    }

    #[test]
    fn rejects_malformed_architecture_interface_and_machine_guid() {
        let mut options = pxe_options();
        options
            .iter_mut()
            .find(|(code, _)| *code == 93)
            .expect("architecture")
            .1 = vec![0, 9, 0];
        let borrowed = options
            .iter()
            .map(|(code, value)| (*code, value.as_slice()))
            .collect::<Vec<_>>();
        let request = DhcpV4Request::parse(&build_request(&borrowed))
            .expect("DHCP packet is structurally valid");
        assert_eq!(
            request.pxe_client_identity(),
            Err(DhcpError::InvalidPxeArchitecture)
        );

        let options = pxe_options();
        let mut borrowed = options
            .iter()
            .map(|(code, value)| (*code, value.as_slice()))
            .collect::<Vec<_>>();
        borrowed
            .iter_mut()
            .find(|(code, _)| *code == 94)
            .expect("UNDI")
            .1 = &[2, 3, 16];
        let request = DhcpV4Request::parse(&build_request(&borrowed))
            .expect("DHCP packet is structurally valid");
        assert_eq!(
            request.pxe_client_identity(),
            Err(DhcpError::UnsupportedNetworkInterface(2))
        );

        let mut options = pxe_options();
        options
            .iter_mut()
            .find(|(code, _)| *code == 97)
            .expect("GUID")
            .1[0] = 1;
        let borrowed = options
            .iter()
            .map(|(code, value)| (*code, value.as_slice()))
            .collect::<Vec<_>>();
        let request = DhcpV4Request::parse(&build_request(&borrowed))
            .expect("DHCP packet is structurally valid");
        assert_eq!(
            request.pxe_client_identity(),
            Err(DhcpError::InvalidPxeMachineIdentifier)
        );
    }

    #[test]
    fn exposes_request_address_fields_without_reinterpreting_them() {
        let mut packet = build_request(&[(53, &[1])]);
        packet[12..16].copy_from_slice(&[192, 0, 2, 10]);
        packet[24..28].copy_from_slice(&[192, 0, 2, 1]);
        let request = DhcpV4Request::parse(&packet).expect("valid DHCP request");
        assert_eq!(request.client_ip_address, Ipv4Addr::new(192, 0, 2, 10));
        assert_eq!(
            request.relay_agent_ip_address,
            Ipv4Addr::new(192, 0, 2, 1)
        );
    }
}
