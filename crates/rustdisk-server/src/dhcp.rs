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
const OPTION_VENDOR_SPECIFIC_INFORMATION: u8 = 43;
const OPTION_PXE_CLIENT_ARCHITECTURE: u8 = 93;
const OPTION_PXE_CLIENT_NETWORK_INTERFACE: u8 = 94;
const OPTION_PXE_CLIENT_MACHINE_IDENTIFIER: u8 = 97;
const OPTION_BOOTFILE_NAME: u8 = 67;
const OPTION_END: u8 = 255;

const PXE_SUBOPTION_PAD: u8 = 0;
const PXE_SUBOPTION_DISCOVERY_CONTROL: u8 = 6;
const PXE_SUBOPTION_BOOT_SERVERS: u8 = 8;
const PXE_SUBOPTION_BOOT_MENU: u8 = 9;
const PXE_SUBOPTION_BOOT_MENU_PROMPT: u8 = 10;
const PXE_SUBOPTION_CREDENTIAL_TYPES: u8 = 12;
const PXE_SUBOPTION_BOOT_ITEM: u8 = 71;
const PXE_SUBOPTION_END: u8 = 255;
const PXE_BOOT_ITEM_CREDENTIALS_FLAG: u16 = 0x8000;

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
    InvalidPxeVendorOptions,
    MissingPxeCredentialTypes,
    DuplicatePxeVendorSuboption(u8),
    InvalidPxeVendorSuboptionLength(u8),
    NotPxeBootServerRequest,
    PxeCredentialsUnsupported,
    ClientAddressMissing,
    InvalidBootServerAddress,
    InvalidBootFileName,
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
            Self::InvalidOptionOverload => formatter
                .write_str("DHCP option overload is malformed or appears in an overloaded field"),
            Self::MissingMessageType => {
                formatter.write_str("DHCP request is missing message type option 53")
            }
            Self::InvalidOptionLength(code) => {
                write!(formatter, "DHCP option {code} has an invalid length")
            }
            Self::MissingPxeOption(code) => {
                write!(formatter, "PXE client is missing required option {code}")
            }
            Self::InvalidPxeArchitecture => formatter
                .write_str("PXE architecture option 93 must contain one or more 16-bit values"),
            Self::UnsupportedHardwareType => formatter
                .write_str("initial PXE profile supports Ethernet hardware addresses of six bytes"),
            Self::UnsupportedNetworkInterface(value) => {
                write!(
                    formatter,
                    "PXE network interface type {value} is not supported"
                )
            }
            Self::InvalidPxeMachineIdentifier => formatter
                .write_str("PXE machine identifier option 97 is not a supported 16-byte GUID"),
            Self::InvalidPxeVendorOptions => {
                formatter.write_str("PXE vendor option 43 is malformed")
            }
            Self::MissingPxeCredentialTypes => {
                formatter.write_str("PXE credentials request is missing suboption 12")
            }
            Self::DuplicatePxeVendorSuboption(code) => {
                write!(
                    formatter,
                    "PXE vendor suboption {code} appears more than once"
                )
            }
            Self::InvalidPxeVendorSuboptionLength(code) => {
                write!(
                    formatter,
                    "PXE vendor suboption {code} has an invalid length"
                )
            }
            Self::NotPxeBootServerRequest => {
                formatter.write_str("DHCP message is not a PXE boot-server discovery request")
            }
            Self::PxeCredentialsUnsupported => {
                formatter.write_str("PXE credentials requests are not implemented")
            }
            Self::ClientAddressMissing => {
                formatter.write_str("PXE boot-server request does not contain a client IPv4 address")
            }
            Self::InvalidBootServerAddress => {
                formatter.write_str("PXE reply server addresses must be specific unicast IPv4 addresses")
            }
            Self::InvalidBootFileName => {
                formatter.write_str("PXE boot filename must be a safe relative ASCII path of at most 127 bytes")
            }
        }
    }
}

impl std::error::Error for DhcpError {}

/// A validated BOOTREQUEST/DHCPv4 packet with its options fully decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DhcpV4Request {
    pub hardware_type: u8,
    pub hardware_address_length: u8,
    pub hops: u8,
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

/// Static settings for one PXE Boot Server ACK response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PxeBootServiceAckConfig {
    /// IP address identifying the responding boot service in option 54.
    pub server_identifier: Ipv4Addr,
    /// IP address of the TFTP next-server placed in siaddr.
    pub next_server: Ipv4Addr,
    /// Relative boot artifact path placed in the BOOTP file field and option 67.
    pub boot_file_name: String,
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
            if file_options
                .iter()
                .any(|(code, _)| *code == OPTION_OVERLOAD)
            {
                return Err(DhcpError::InvalidOptionOverload);
            }
            append_options(&mut options, &mut option_count, file_options)?;
        }

        if overload & OPTION_OVERLOAD_SNAME != 0 {
            let sname_options = parse_option_field(&packet[44..108])?;
            if sname_options
                .iter()
                .any(|(code, _)| *code == OPTION_OVERLOAD)
            {
                return Err(DhcpError::InvalidOptionOverload);
            }
            append_options(&mut options, &mut option_count, sname_options)?;
        }

        let mut client_hardware_address = [0_u8; 16];
        client_hardware_address.copy_from_slice(&packet[28..44]);

        let request = Self {
            hardware_type: packet[1],
            hardware_address_length,
            hops: packet[3],
            transaction_id: u32::from_be_bytes(packet[4..8].try_into().expect("fixed DHCP field")),
            seconds_elapsed: u16::from_be_bytes(
                packet[8..10].try_into().expect("fixed DHCP field"),
            ),
            flags: u16::from_be_bytes(packet[10..12].try_into().expect("fixed DHCP field")),
            client_ip_address: Ipv4Addr::new(packet[12], packet[13], packet[14], packet[15]),
            your_ip_address: Ipv4Addr::new(packet[16], packet[17], packet[18], packet[19]),
            server_ip_address: Ipv4Addr::new(packet[20], packet[21], packet[22], packet[23]),
            relay_agent_ip_address: Ipv4Addr::new(packet[24], packet[25], packet[26], packet[27]),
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
            .ok_or(DhcpError::MissingPxeOption(OPTION_PXE_CLIENT_ARCHITECTURE))?;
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
            return Err(DhcpError::UnsupportedNetworkInterface(interface_data[0]));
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

    /// Decodes option 43 when this is a PXE client request.
    ///
    /// PXE-specific suboptions are encapsulated inside DHCP option 43. Unknown
    /// suboptions are retained so callers do not need to discard vendor data.
    pub fn pxe_vendor_options(&self) -> Result<Option<PxeVendorOptions>, DhcpError> {
        let Some(vendor_class) = self.vendor_class_identifier()? else {
            return Ok(None);
        };
        if !vendor_class.starts_with(b"PXEClient") {
            return Ok(None);
        }
        let Some(data) = self.unique_option(OPTION_VENDOR_SPECIFIC_INFORMATION)? else {
            return Ok(None);
        };
        parse_pxe_vendor_options(data).map(Some)
    }

    /// Decodes a PXE boot-server discovery request from DHCPREQUEST or
    /// DHCPINFORM packets after the caller has confirmed the PXE discovery
    /// endpoint rather than the ordinary DHCP lease endpoint.
    ///
    /// Option 43 is optional; when option 71 is absent the PXE default is
    /// server type 0, layer 0. The layer MSB marks a credentials request.
    /// RustDisk only classifies this request; it does not implement PXE
    /// credentials/authentication.
    pub fn pxe_boot_server_request(&self) -> Result<Option<PxeBootServerRequest>, DhcpError> {
        let message_type = self.message_type()?;
        if !matches!(
            message_type,
            DhcpMessageType::Request | DhcpMessageType::Inform
        ) {
            return Ok(None);
        }

        let Some(identity) = self.pxe_client_identity()? else {
            return Ok(None);
        };
        let vendor_options = self.pxe_vendor_options()?.unwrap_or_default();
        let boot_item = vendor_options.boot_item.unwrap_or_default();

        if boot_item.is_credentials_request()
            && message_type == DhcpMessageType::Request
            && vendor_options.credential_types.is_none()
        {
            return Err(DhcpError::MissingPxeCredentialTypes);
        }

        Ok(Some(PxeBootServerRequest {
            identity,
            boot_item,
        }))
    }


    /// Builds a PXE Boot Server ACK after the caller has confirmed that the
    /// packet arrived on the PXE discovery endpoint, not the ordinary DHCP
    /// lease endpoint.
    ///
    /// This function never assigns an address: it requires the address already
    /// present in ciaddr, clears ciaddr in the reply, and places that same
    /// client address in yiaddr as required by the PXE Boot Server ACK format.
    /// Credentials requests are deliberately rejected until a separate,
    /// authenticated integrity flow is implemented.
    pub fn build_pxe_boot_server_ack(
        &self,
        config: &PxeBootServiceAckConfig,
    ) -> Result<Vec<u8>, DhcpError> {
        let discovery = self
            .pxe_boot_server_request()?
            .ok_or(DhcpError::NotPxeBootServerRequest)?;
        if discovery.boot_item.is_credentials_request() {
            return Err(DhcpError::PxeCredentialsUnsupported);
        }
        if self.client_ip_address.is_unspecified() {
            return Err(DhcpError::ClientAddressMissing);
        }
        for address in [config.server_identifier, config.next_server] {
            if address.is_unspecified() || address.is_multicast() || address == Ipv4Addr::BROADCAST
            {
                return Err(DhcpError::InvalidBootServerAddress);
            }
        }
        validate_boot_file_name(&config.boot_file_name)?;

        let vendor_class = self
            .unique_option(OPTION_VENDOR_CLASS_IDENTIFIER)?
            .ok_or(DhcpError::MissingPxeOption(OPTION_VENDOR_CLASS_IDENTIFIER))?;
        let architecture = self
            .unique_option(OPTION_PXE_CLIENT_ARCHITECTURE)?
            .ok_or(DhcpError::MissingPxeOption(OPTION_PXE_CLIENT_ARCHITECTURE))?;
        let network_interface = self
            .unique_option(OPTION_PXE_CLIENT_NETWORK_INTERFACE)?
            .ok_or(DhcpError::MissingPxeOption(
                OPTION_PXE_CLIENT_NETWORK_INTERFACE,
            ))?;

        let mut vendor_options = Vec::with_capacity(7);
        vendor_options.extend_from_slice(&[PXE_SUBOPTION_BOOT_ITEM, 4]);
        vendor_options.extend_from_slice(&discovery.boot_item.server_type.to_be_bytes());
        vendor_options.extend_from_slice(&discovery.boot_item.layer().to_be_bytes());
        vendor_options.push(PXE_SUBOPTION_END);

        let mut options = Vec::with_capacity(96 + config.boot_file_name.len());
        append_dhcp_option(&mut options, OPTION_MESSAGE_TYPE, &[5])?;
        append_dhcp_option(&mut options, 54, &config.server_identifier.octets())?;
        append_dhcp_option(&mut options, OPTION_VENDOR_CLASS_IDENTIFIER, vendor_class)?;
        append_dhcp_option(&mut options, OPTION_PXE_CLIENT_ARCHITECTURE, architecture)?;
        append_dhcp_option(
            &mut options,
            OPTION_PXE_CLIENT_NETWORK_INTERFACE,
            network_interface,
        )?;

        let mut machine_identifier = [0_u8; 17];
        machine_identifier[1..].copy_from_slice(&discovery.identity.machine_guid);
        append_dhcp_option(
            &mut options,
            OPTION_PXE_CLIENT_MACHINE_IDENTIFIER,
            &machine_identifier,
        )?;
        append_dhcp_option(
            &mut options,
            OPTION_VENDOR_SPECIFIC_INFORMATION,
            &vendor_options,
        )?;
        append_dhcp_option(
            &mut options,
            OPTION_BOOTFILE_NAME,
            config.boot_file_name.as_bytes(),
        )?;
        options.push(OPTION_END);

        let packet_size = DHCP_OPTIONS_OFFSET
            .checked_add(options.len())
            .ok_or(DhcpError::PacketTooLarge)?;
        if packet_size > MAX_DHCP_PACKET_BYTES {
            return Err(DhcpError::PacketTooLarge);
        }

        let mut reply = vec![0_u8; packet_size];
        reply[0] = 2; // BOOTREPLY
        reply[1] = self.hardware_type;
        reply[2] = self.hardware_address_length;
        reply[3] = self.hops;
        reply[4..8].copy_from_slice(&self.transaction_id.to_be_bytes());
        reply[8..10].copy_from_slice(&self.seconds_elapsed.to_be_bytes());
        reply[10..12].copy_from_slice(&self.flags.to_be_bytes());
        // PXE Boot Server ACK: ciaddr is zero and yiaddr carries the
        // client's already-assigned IPv4 address.
        reply[12..16].copy_from_slice(&Ipv4Addr::UNSPECIFIED.octets());
        reply[16..20].copy_from_slice(&self.client_ip_address.octets());
        reply[20..24].copy_from_slice(&config.next_server.octets());
        reply[24..28].copy_from_slice(&self.relay_agent_ip_address.octets());
        reply[28..44].copy_from_slice(&self.client_hardware_address);
        reply[108..108 + config.boot_file_name.len()]
            .copy_from_slice(config.boot_file_name.as_bytes());
        reply[DHCP_FIXED_HEADER_BYTES..DHCP_OPTIONS_OFFSET].copy_from_slice(&DHCP_MAGIC_COOKIE);
        reply[DHCP_OPTIONS_OFFSET..].copy_from_slice(&options);
        Ok(reply)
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

/// PXE vendor-specific options encapsulated in DHCP option 43.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PxeVendorOptions {
    pub discovery_control: Option<u8>,
    pub boot_servers: Option<Vec<PxeBootServer>>,
    pub boot_menu: Option<Vec<PxeBootMenuEntry>>,
    pub boot_menu_prompt: Option<PxeBootMenuPrompt>,
    pub credential_types: Option<Vec<u8>>,
    pub boot_item: Option<PxeBootMenuItem>,
    pub unknown_suboptions: BTreeMap<u8, Vec<Vec<u8>>>,
}

/// A boot server advertised through PXE vendor suboption 8.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PxeBootServer {
    pub server_type: u16,
    /// None means the PXE server list accepts any server of this type.
    pub address: Option<Ipv4Addr>,
}

/// A user-visible boot menu entry from PXE vendor suboption 9.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PxeBootMenuEntry {
    pub server_type: u16,
    pub description: Vec<u8>,
}

/// Menu prompt timeout and bytes from PXE vendor suboption 10.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PxeBootMenuPrompt {
    pub timeout_seconds: u8,
    pub prompt: Vec<u8>,
}

/// Requested boot-server type and layer from PXE vendor suboption 71.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PxeBootMenuItem {
    pub server_type: u16,
    pub raw_layer: u16,
}

impl PxeBootMenuItem {
    /// Returns the requested image layer, excluding the credentials flag.
    #[must_use]
    pub fn layer(&self) -> u16 {
        self.raw_layer & !PXE_BOOT_ITEM_CREDENTIALS_FLAG
    }

    /// Returns true when the client requests credentials for the boot image.
    #[must_use]
    pub fn is_credentials_request(&self) -> bool {
        self.raw_layer & PXE_BOOT_ITEM_CREDENTIALS_FLAG != 0
    }
}

/// A PXE Boot Server Discovery request parsed from DHCPREQUEST or DHCPINFORM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PxeBootServerRequest {
    pub identity: PxeClientIdentity,
    pub boot_item: PxeBootMenuItem,
}

/// PXE client network interface identifier from option 94.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PxeNetworkInterfaceId {
    pub interface_type: u8,
    pub major_revision: u8,
    pub minor_revision: u8,
}

fn validate_boot_file_name(filename: &str) -> Result<(), DhcpError> {
    if filename.is_empty()
        || filename.len() > 127
        || !filename.is_ascii()
        || filename.contains('\\')
        || filename.contains(':')
        || filename.starts_with('/')
        || filename
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(DhcpError::InvalidBootFileName);
    }
    Ok(())
}

fn append_dhcp_option(destination: &mut Vec<u8>, code: u8, value: &[u8]) -> Result<(), DhcpError> {
    let length = u8::try_from(value.len()).map_err(|_| DhcpError::InvalidOptionLength(code))?;
    destination.push(code);
    destination.push(length);
    destination.extend_from_slice(value);
    Ok(())
}

fn parse_pxe_vendor_options(data: &[u8]) -> Result<PxeVendorOptions, DhcpError> {
    let mut parsed = PxeVendorOptions::default();
    let mut singleton_suboptions = BTreeMap::<u8, ()>::new();
    let mut cursor = 0;
    let mut found_end = false;

    while cursor < data.len() {
        let code = data[cursor];
        cursor += 1;

        match code {
            PXE_SUBOPTION_PAD => continue,
            PXE_SUBOPTION_END => {
                found_end = true;
                if data[cursor..].iter().any(|byte| *byte != PXE_SUBOPTION_PAD) {
                    return Err(DhcpError::InvalidPxeVendorOptions);
                }
                break;
            }
            _ => {
                if cursor >= data.len() {
                    return Err(DhcpError::InvalidPxeVendorOptions);
                }
                let length = usize::from(data[cursor]);
                cursor += 1;
                let end = cursor
                    .checked_add(length)
                    .ok_or(DhcpError::InvalidPxeVendorOptions)?;
                if end > data.len() {
                    return Err(DhcpError::InvalidPxeVendorOptions);
                }
                let value = &data[cursor..end];
                cursor = end;

                if matches!(
                    code,
                    PXE_SUBOPTION_DISCOVERY_CONTROL
                        | PXE_SUBOPTION_BOOT_SERVERS
                        | PXE_SUBOPTION_BOOT_MENU
                        | PXE_SUBOPTION_BOOT_MENU_PROMPT
                        | PXE_SUBOPTION_CREDENTIAL_TYPES
                        | PXE_SUBOPTION_BOOT_ITEM
                ) && singleton_suboptions.insert(code, ()).is_some()
                {
                    return Err(DhcpError::DuplicatePxeVendorSuboption(code));
                }

                match code {
                    PXE_SUBOPTION_DISCOVERY_CONTROL => {
                        if value.len() != 1 {
                            return Err(DhcpError::InvalidPxeVendorSuboptionLength(code));
                        }
                        parsed.discovery_control = Some(value[0]);
                    }
                    PXE_SUBOPTION_BOOT_SERVERS => {
                        let mut servers = Vec::new();
                        let mut server_cursor = 0;
                        while server_cursor < value.len() {
                            if value.len() - server_cursor < 3 {
                                return Err(DhcpError::InvalidPxeVendorSuboptionLength(code));
                            }
                            let server_type = u16::from_be_bytes([
                                value[server_cursor],
                                value[server_cursor + 1],
                            ]);
                            let server_count = usize::from(value[server_cursor + 2]);
                            server_cursor += 3;
                            let address_bytes = server_count
                                .checked_mul(4)
                                .ok_or(DhcpError::InvalidPxeVendorSuboptionLength(code))?;
                            let address_end = server_cursor
                                .checked_add(address_bytes)
                                .ok_or(DhcpError::InvalidPxeVendorSuboptionLength(code))?;
                            if address_end > value.len() {
                                return Err(DhcpError::InvalidPxeVendorSuboptionLength(code));
                            }
                            if server_count == 0 {
                                servers.push(PxeBootServer {
                                    server_type,
                                    address: None,
                                });
                            } else {
                                for octets in value[server_cursor..address_end].chunks_exact(4) {
                                    servers.push(PxeBootServer {
                                        server_type,
                                        address: Some(Ipv4Addr::new(
                                            octets[0], octets[1], octets[2], octets[3],
                                        )),
                                    });
                                }
                            }
                            server_cursor = address_end;
                        }
                        if servers.is_empty() {
                            return Err(DhcpError::InvalidPxeVendorSuboptionLength(code));
                        }
                        parsed.boot_servers = Some(servers);
                    }
                    PXE_SUBOPTION_BOOT_MENU => {
                        let mut entries = Vec::new();
                        let mut menu_cursor = 0;
                        while menu_cursor < value.len() {
                            if value.len() - menu_cursor < 3 {
                                return Err(DhcpError::InvalidPxeVendorSuboptionLength(code));
                            }
                            let server_type =
                                u16::from_be_bytes([value[menu_cursor], value[menu_cursor + 1]]);
                            let description_length = usize::from(value[menu_cursor + 2]);
                            menu_cursor += 3;
                            let description_end = menu_cursor
                                .checked_add(description_length)
                                .ok_or(DhcpError::InvalidPxeVendorSuboptionLength(code))?;
                            if description_end > value.len() {
                                return Err(DhcpError::InvalidPxeVendorSuboptionLength(code));
                            }
                            entries.push(PxeBootMenuEntry {
                                server_type,
                                description: value[menu_cursor..description_end].to_vec(),
                            });
                            menu_cursor = description_end;
                        }
                        if entries.is_empty() {
                            return Err(DhcpError::InvalidPxeVendorSuboptionLength(code));
                        }
                        parsed.boot_menu = Some(entries);
                    }
                    PXE_SUBOPTION_BOOT_MENU_PROMPT => {
                        if value.is_empty() {
                            return Err(DhcpError::InvalidPxeVendorSuboptionLength(code));
                        }
                        parsed.boot_menu_prompt = Some(PxeBootMenuPrompt {
                            timeout_seconds: value[0],
                            prompt: value[1..].to_vec(),
                        });
                    }
                    PXE_SUBOPTION_CREDENTIAL_TYPES => {
                        if value.is_empty() || value.len() % 4 != 0 {
                            return Err(DhcpError::InvalidPxeVendorSuboptionLength(code));
                        }
                        parsed.credential_types = Some(value.to_vec());
                    }
                    PXE_SUBOPTION_BOOT_ITEM => {
                        if value.len() != 4 {
                            return Err(DhcpError::InvalidPxeVendorSuboptionLength(code));
                        }
                        parsed.boot_item = Some(PxeBootMenuItem {
                            server_type: u16::from_be_bytes([value[0], value[1]]),
                            raw_layer: u16::from_be_bytes([value[2], value[3]]),
                        });
                    }
                    _ => parsed
                        .unknown_suboptions
                        .entry(code)
                        .or_default()
                        .push(value.to_vec()),
                }
            }
        }
    }

    if !found_end {
        return Err(DhcpError::InvalidPxeVendorOptions);
    }
    Ok(parsed)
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

    fn encode_pxe_vendor(suboptions: &[(u8, &[u8])]) -> Vec<u8> {
        let mut encoded = Vec::new();
        for (code, value) in suboptions {
            encoded.push(*code);
            encoded.push(u8::try_from(value.len()).expect("PXE test option fits"));
            encoded.extend_from_slice(value);
        }
        encoded.push(255);
        encoded
    }

    #[test]
    fn decodes_encapsulated_pxe_boot_server_list_and_menu() {
        let servers = [0, 0, 1, 192, 0, 2, 20];
        let menu = [0, 0, 4, b'B', b'o', b'o', b't'];
        let prompt = [5, b'P', b'r', b'e', b's', b's'];
        let boot_item = [0, 0, 0, 2];
        let vendor = encode_pxe_vendor(&[
            (6, &[7]),
            (8, &servers),
            (9, &menu),
            (10, &prompt),
            (71, &boot_item),
            (200, &[0xAA, 0xBB]),
        ]);

        let mut options = pxe_options();
        options.push((43, vendor));
        let borrowed = options
            .iter()
            .map(|(code, value)| (*code, value.as_slice()))
            .collect::<Vec<_>>();
        let request = DhcpV4Request::parse(&build_request(&borrowed)).expect("valid PXE option 43");
        let vendor = request
            .pxe_vendor_options()
            .expect("PXE vendor options")
            .expect("PXE client");

        assert_eq!(vendor.discovery_control, Some(7));
        assert_eq!(
            vendor.boot_servers,
            Some(vec![super::PxeBootServer {
                server_type: 0,
                address: Some(Ipv4Addr::new(192, 0, 2, 20))
            }])
        );
        assert_eq!(
            vendor.boot_menu,
            Some(vec![super::PxeBootMenuEntry {
                server_type: 0,
                description: b"Boot".to_vec()
            }])
        );
        assert_eq!(
            vendor.boot_menu_prompt,
            Some(super::PxeBootMenuPrompt {
                timeout_seconds: 5,
                prompt: b"Press".to_vec()
            })
        );
        assert_eq!(
            vendor.boot_item,
            Some(super::PxeBootMenuItem {
                server_type: 0,
                raw_layer: 2
            })
        );
        assert_eq!(
            vendor.unknown_suboptions.get(&200),
            Some(&vec![vec![0xAA, 0xBB]])
        );
    }

    #[test]
    fn supports_multiple_boot_server_types_and_unrestricted_server_groups() {
        let servers = [
            0, 0, 1, 192, 0, 2, 20, // server type 0 with one address
            0, 1, 0, // server type 1 accepts any server address
        ];
        let vendor = encode_pxe_vendor(&[(8, &servers)]);
        let mut options = pxe_options();
        options.push((43, vendor));
        let borrowed = options
            .iter()
            .map(|(code, value)| (*code, value.as_slice()))
            .collect::<Vec<_>>();
        let request = DhcpV4Request::parse(&build_request(&borrowed))
            .expect("valid grouped PXE boot server list");
        let vendor = request
            .pxe_vendor_options()
            .expect("PXE vendor options")
            .expect("PXE client");

        assert_eq!(
            vendor.boot_servers,
            Some(vec![
                super::PxeBootServer {
                    server_type: 0,
                    address: Some(Ipv4Addr::new(192, 0, 2, 20)),
                },
                super::PxeBootServer {
                    server_type: 1,
                    address: None,
                },
            ])
        );
    }

    #[test]
    fn defaults_missing_boot_menu_item_and_option43_to_type_zero_layer_zero() {
        let mut options = pxe_options();
        options[0] = (53, vec![3]);
        let borrowed = options
            .iter()
            .map(|(code, value)| (*code, value.as_slice()))
            .collect::<Vec<_>>();
        let request = DhcpV4Request::parse(&build_request(&borrowed))
            .expect("valid PXE boot discovery request");
        let discovery = request
            .pxe_boot_server_request()
            .expect("PXE boot server request")
            .expect("default boot item");

        assert_eq!(
            discovery.boot_item,
            super::PxeBootMenuItem {
                server_type: 0,
                raw_layer: 0,
            }
        );
    }

    #[test]
    fn identifies_bootfile_and_credentials_discovery_requests() {
        let boot_item = [0, 0, 0, 0];
        let mut options = pxe_options();
        options[0] = (53, vec![3]);
        options.push((43, encode_pxe_vendor(&[(71, &boot_item)])));
        let borrowed = options
            .iter()
            .map(|(code, value)| (*code, value.as_slice()))
            .collect::<Vec<_>>();
        let packet = build_request(&borrowed);
        let request = DhcpV4Request::parse(&packet).expect("valid PXE boot request");
        let discovery = request
            .pxe_boot_server_request()
            .expect("PXE boot server request")
            .expect("PXE boot item");
        assert_eq!(discovery.boot_item.server_type, 0);
        assert_eq!(discovery.boot_item.layer(), 0);
        assert!(!discovery.boot_item.is_credentials_request());

        let credential_item = [0, 0, 0x80, 0];
        let mut options = pxe_options();
        options[0] = (53, vec![3]);
        options.push((
            43,
            encode_pxe_vendor(&[(12, &[0, 0, 0, 1]), (71, &credential_item)]),
        ));
        let borrowed = options
            .iter()
            .map(|(code, value)| (*code, value.as_slice()))
            .collect::<Vec<_>>();
        let request =
            DhcpV4Request::parse(&build_request(&borrowed)).expect("valid PXE credentials request");
        let discovery = request
            .pxe_boot_server_request()
            .expect("PXE boot server request")
            .expect("PXE boot item");
        assert_eq!(discovery.boot_item.layer(), 0);
        assert!(discovery.boot_item.is_credentials_request());

        let mut options = pxe_options();
        options[0] = (53, vec![3]);
        options.push((43, encode_pxe_vendor(&[(71, &credential_item)])));
        let borrowed = options
            .iter()
            .map(|(code, value)| (*code, value.as_slice()))
            .collect::<Vec<_>>();
        let request = DhcpV4Request::parse(&build_request(&borrowed))
            .expect("outer credentials request is valid");
        assert_eq!(
            request.pxe_boot_server_request(),
            Err(DhcpError::MissingPxeCredentialTypes)
        );
    }

    #[test]
    fn rejects_malformed_pxe_vendor_options_and_duplicate_boot_items() {
        let mut options = pxe_options();
        options.push((43, vec![71, 4, 0, 0, 0, 0]));
        let borrowed = options
            .iter()
            .map(|(code, value)| (*code, value.as_slice()))
            .collect::<Vec<_>>();
        let request =
            DhcpV4Request::parse(&build_request(&borrowed)).expect("outer DHCP option is valid");
        assert_eq!(
            request.pxe_vendor_options(),
            Err(DhcpError::InvalidPxeVendorOptions)
        );

        let mut options = pxe_options();
        options.push((
            43,
            encode_pxe_vendor(&[(71, &[0, 0, 0, 0]), (71, &[0, 0, 0, 1])]),
        ));
        let borrowed = options
            .iter()
            .map(|(code, value)| (*code, value.as_slice()))
            .collect::<Vec<_>>();
        let request =
            DhcpV4Request::parse(&build_request(&borrowed)).expect("outer DHCP option is valid");
        assert_eq!(
            request.pxe_vendor_options(),
            Err(DhcpError::DuplicatePxeVendorSuboption(71))
        );

        let mut options = pxe_options();
        options.push((43, encode_pxe_vendor(&[(71, &[0, 0, 0])])));
        let borrowed = options
            .iter()
            .map(|(code, value)| (*code, value.as_slice()))
            .collect::<Vec<_>>();
        let request =
            DhcpV4Request::parse(&build_request(&borrowed)).expect("outer DHCP option is valid");
        assert_eq!(
            request.pxe_vendor_options(),
            Err(DhcpError::InvalidPxeVendorSuboptionLength(71))
        );
    }

    #[test]
    fn builds_pxe_boot_server_ack_without_assigning_a_new_client_address() {
        let boot_item = [0, 0, 0, 2];
        let mut options = pxe_options();
        options[0] = (53, vec![3]);
        options.push((43, encode_pxe_vendor(&[(71, &boot_item)])));
        let borrowed = options
            .iter()
            .map(|(code, value)| (*code, value.as_slice()))
            .collect::<Vec<_>>();
        let mut packet = build_request(&borrowed);
        packet[3] = 2;
        packet[12..16].copy_from_slice(&[192, 0, 2, 50]);
        packet[24..28].copy_from_slice(&[192, 0, 2, 1]);

        let request = DhcpV4Request::parse(&packet).expect("valid PXE discovery request");
        let reply = request
            .build_pxe_boot_server_ack(&super::PxeBootServiceAckConfig {
                server_identifier: Ipv4Addr::new(192, 0, 2, 5),
                next_server: Ipv4Addr::new(192, 0, 2, 6),
                boot_file_name: "boot/uefi/bootx64.efi".to_owned(),
            })
            .expect("build PXE ACK");

        assert_eq!(reply[0], 2);
        assert_eq!(reply[1], 1);
        assert_eq!(reply[2], 6);
        assert_eq!(reply[3], 2);
        assert_eq!(&reply[4..8], &0x1234_5678_u32.to_be_bytes());
        assert_eq!(&reply[10..12], &0x8000_u16.to_be_bytes());
        assert_eq!(&reply[12..16], &[0, 0, 0, 0]);
        assert_eq!(&reply[16..20], &[192, 0, 2, 50]);
        assert_eq!(&reply[20..24], &[192, 0, 2, 6]);
        assert_eq!(&reply[24..28], &[192, 0, 2, 1]);
        assert_eq!(&reply[28..34], &[0x02, 0, 0, 0, 0, 1]);
        assert_eq!(
            &reply[108..108 + "boot/uefi/bootx64.efi".len()],
            b"boot/uefi/bootx64.efi"
        );
        assert_eq!(&reply[236..240], &[99, 130, 83, 99]);

        let reply_options =
            super::parse_option_field(&reply[240..]).expect("parse generated DHCP options");
        let option = |code: u8| {
            reply_options
                .iter()
                .find(|(option_code, _)| *option_code == code)
                .map(|(_, value)| value.as_slice())
        };
        assert_eq!(option(53), Some(&[5][..]));
        assert_eq!(option(54), Some(&[192, 0, 2, 5][..]));
        assert_eq!(
            option(60),
            Some(b"PXEClient:Arch:00009:UNDI:003016".as_slice())
        );
        assert_eq!(option(93), Some(&[0, 9, 0, 0][..]));
        assert_eq!(option(94), Some(&[1, 3, 16][..]));
        assert_eq!(option(67), Some(b"boot/uefi/bootx64.efi".as_slice()));

        let machine_id = option(97).expect("PXE machine identifier option");
        assert_eq!(machine_id.len(), 17);
        assert_eq!(machine_id[0], 0);
        let vendor = super::parse_pxe_vendor_options(option(43).expect("PXE vendor option"))
            .expect("parse PXE vendor option");
        assert_eq!(
            vendor.boot_item,
            Some(super::PxeBootMenuItem {
                server_type: 0,
                raw_layer: 2,
            })
        );
    }

    #[test]
    fn rejects_unsafe_pxe_ack_addresses_filenames_and_credentials_requests() {
        let mut options = pxe_options();
        options[0] = (53, vec![3]);
        options.push((43, encode_pxe_vendor(&[(71, &[0, 0, 0, 0])])));
        let borrowed = options
            .iter()
            .map(|(code, value)| (*code, value.as_slice()))
            .collect::<Vec<_>>();
        let mut packet = build_request(&borrowed);
        packet[12..16].copy_from_slice(&[192, 0, 2, 50]);
        let request = DhcpV4Request::parse(&packet).expect("valid PXE request");
        let config = super::PxeBootServiceAckConfig {
            server_identifier: Ipv4Addr::new(192, 0, 2, 5),
            next_server: Ipv4Addr::new(192, 0, 2, 6),
            boot_file_name: "../secret.efi".to_owned(),
        };
        assert_eq!(
            request.build_pxe_boot_server_ack(&config),
            Err(DhcpError::InvalidBootFileName)
        );

        let mut bad_address_config = config.clone();
        bad_address_config.boot_file_name = "bootx64.efi".to_owned();
        bad_address_config.next_server = Ipv4Addr::UNSPECIFIED;
        assert_eq!(
            request.build_pxe_boot_server_ack(&bad_address_config),
            Err(DhcpError::InvalidBootServerAddress)
        );

        let mut no_client_address = packet.clone();
        no_client_address[12..16].copy_from_slice(&[0, 0, 0, 0]);
        let no_ip_request =
            DhcpV4Request::parse(&no_client_address).expect("PXE request without ciaddr");
        assert_eq!(
            no_ip_request.build_pxe_boot_server_ack(&bad_address_config),
            Err(DhcpError::ClientAddressMissing)
        );

        let credential_item = [0, 0, 0x80, 0];
        let credential_types = [0, 0, 0, 1];
        let mut credential_options = pxe_options();
        credential_options[0] = (53, vec![3]);
        credential_options.push((
            43,
            encode_pxe_vendor(&[(12, &credential_types), (71, &credential_item)]),
        ));
        let credential_borrowed = credential_options
            .iter()
            .map(|(code, value)| (*code, value.as_slice()))
            .collect::<Vec<_>>();
        let mut credential_packet = build_request(&credential_borrowed);
        credential_packet[12..16].copy_from_slice(&[192, 0, 2, 50]);
        let credential_request =
            DhcpV4Request::parse(&credential_packet).expect("valid credentials discovery");
        let safe_config = super::PxeBootServiceAckConfig {
            server_identifier: Ipv4Addr::new(192, 0, 2, 5),
            next_server: Ipv4Addr::new(192, 0, 2, 6),
            boot_file_name: "bootx64.efi".to_owned(),
        };
        assert_eq!(
            credential_request.build_pxe_boot_server_ack(&safe_config),
            Err(DhcpError::PxeCredentialsUnsupported)
        );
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
                0x10, 0x21, 0x32, 0x43, 0x54, 0x65, 0x76, 0x87, 0x98, 0xA9, 0xBA, 0xCB, 0xDC, 0xED,
                0xFE, 0x0F,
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
        assert_eq!(request.relay_agent_ip_address, Ipv4Addr::new(192, 0, 2, 1));
    }
}
