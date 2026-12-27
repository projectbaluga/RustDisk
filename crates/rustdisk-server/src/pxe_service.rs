//! Allowlisted, interface-scoped PXE ProxyDHCP boot-service discovery.
//!
//! This listener handles only PXE Boot Server Discovery on UDP/4011. It does
//! not listen on DHCP server port 67, allocate leases, support relay agents,
//! answer arbitrary clients, or provide PXE credential requests. Existing DHCP
//! infrastructure remains responsible for client address assignment.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use crate::dhcp::{
    DhcpError, DhcpV4Request, PxeBootServerRequest, PxeBootServiceAckConfig, PxeClientIdentity,
};

const PXE_BOOT_SERVICE_PORT: u16 = 4011;
const DHCP_CLIENT_PORT: u16 = 68;
const DHCP_SERVER_PORT: u16 = 67;
const MAX_DHCP_PACKET_BYTES: usize = 4096;
const MAX_PXE_CLIENT_PROFILES: usize = 512;
const MAX_RATE_LIMIT_ENTRIES: usize = 512;
const MAX_REQUESTS_PER_CLIENT_PER_SECOND: u8 = 4;
const MAX_REQUESTS_PER_SERVER_PER_SECOND: u16 = 128;
const RATE_WINDOW: Duration = Duration::from_secs(1);

/// One explicitly approved PXE client and the boot artifact it may request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PxeClientProfile {
    pub hardware_address: [u8; 6],
    pub machine_guid: [u8; 16],
    pub supported_architectures: Vec<u16>,
    pub boot_server_type: u16,
    pub boot_layer: u16,
    pub boot_file_name: String,
}

impl PxeClientProfile {
    fn validate(&self) -> Result<(), PxeProxyDhcpError> {
        if self.hardware_address.iter().all(|byte| *byte == 0) || self.hardware_address[0] & 1 != 0
        {
            return Err(PxeProxyDhcpError::InvalidClientHardwareAddress);
        }
        if self.machine_guid.iter().all(|byte| *byte == 0) {
            return Err(PxeProxyDhcpError::InvalidClientMachineGuid);
        }
        if self.supported_architectures.is_empty() || self.supported_architectures.len() > 32
        {
            return Err(PxeProxyDhcpError::InvalidArchitectureList);
        }
        let mut unique_architectures = self.supported_architectures.clone();
        unique_architectures.sort_unstable();
        unique_architectures.dedup();
        if unique_architectures.len() != self.supported_architectures.len() {
            return Err(PxeProxyDhcpError::InvalidArchitectureList);
        }
        validate_boot_file_name(&self.boot_file_name)?;
        Ok(())
    }
}

/// Exact client-identity allowlist for boot-service discovery.
#[derive(Debug, Clone)]
pub struct PxeClientRegistry {
    profiles: BTreeMap<([u8; 6], [u8; 16]), PxeClientProfile>,
}

impl PxeClientRegistry {
    /// Creates a registry containing one or more unique MAC/GUID identity pairs.
    pub fn new(profiles: Vec<PxeClientProfile>) -> Result<Self, PxeProxyDhcpError> {
        if profiles.is_empty() {
            return Err(PxeProxyDhcpError::NoClientProfiles);
        }
        if profiles.len() > MAX_PXE_CLIENT_PROFILES {
            return Err(PxeProxyDhcpError::TooManyClientProfiles);
        }

        let mut indexed = BTreeMap::new();
        for profile in profiles {
            profile.validate()?;
            let key = (profile.hardware_address, profile.machine_guid);
            if indexed.insert(key, profile).is_some() {
                return Err(PxeProxyDhcpError::DuplicateClientIdentity);
            }
        }
        Ok(Self { profiles: indexed })
    }

    /// Returns the number of configured client identity pairs.
    #[must_use]
    pub fn len(&self) -> usize {
        self.profiles.len()
    }

    /// Returns true when no client identity is configured.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.profiles.is_empty()
    }

    /// Resolves a profile only when MAC, GUID, architecture, type, and layer match.
    #[must_use]
    pub fn resolve(
        &self,
        identity: &PxeClientIdentity,
        boot_item: crate::dhcp::PxeBootMenuItem,
    ) -> Option<&PxeClientProfile> {
        let profile = self
            .profiles
            .get(&(identity.hardware_address, identity.machine_guid))?;
        if !identity
            .architecture_types
            .iter()
            .any(|architecture| profile.supported_architectures.contains(architecture))
            || boot_item.server_type != profile.boot_server_type
            || boot_item.layer() != profile.boot_layer
        {
            return None;
        }
        Some(profile)
    }
}

/// Errors from ProxyDHCP profile validation, asset checks, or socket operation.
#[derive(Debug)]
pub enum PxeProxyDhcpError {
    Io(io::Error),
    Dhcp(DhcpError),
    InvalidBindAddress,
    InvalidServerAddress,
    NoClientProfiles,
    TooManyClientProfiles,
    DuplicateClientIdentity,
    InvalidClientHardwareAddress,
    InvalidClientMachineGuid,
    InvalidArchitectureList,
    InvalidBootFileName,
    AssetNotFound(String),
    AssetOutsideRoot(String),
    AssetNotRegularFile(String),
}

impl fmt::Display for PxeProxyDhcpError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "PXE ProxyDHCP I/O failed: {error}"),
            Self::Dhcp(error) => write!(formatter, "PXE DHCP packet rejected: {error}"),
            Self::InvalidBindAddress => formatter.write_str(
                "PXE ProxyDHCP requires a specific local unicast IPv4 address on UDP/4011",
            ),
            Self::InvalidServerAddress => formatter.write_str(
                "PXE ProxyDHCP and TFTP server addresses must be specific unicast IPv4 addresses",
            ),
            Self::NoClientProfiles => formatter.write_str("no PXE client profiles are configured"),
            Self::TooManyClientProfiles => {
                formatter.write_str("PXE client profile limit of 512 was exceeded")
            }
            Self::DuplicateClientIdentity => {
                formatter.write_str("duplicate PXE MAC/GUID identity pair")
            }
            Self::InvalidClientHardwareAddress => {
                formatter.write_str("PXE profile MAC address must be non-zero unicast Ethernet")
            }
            Self::InvalidClientMachineGuid => {
                formatter.write_str("PXE profile machine GUID must not be all zero")
            }
            Self::InvalidArchitectureList => {
                formatter.write_str("PXE profile architecture list must contain unique values")
            }
            Self::InvalidBootFileName => {
                formatter.write_str("PXE boot filename must be a safe relative ASCII path")
            }
            Self::AssetNotFound(path) => {
                write!(formatter, "PXE boot asset does not exist: {path}")
            }
            Self::AssetOutsideRoot(path) => {
                write!(
                    formatter,
                    "PXE boot asset resolves outside the TFTP root: {path}"
                )
            }
            Self::AssetNotRegularFile(path) => {
                write!(formatter, "PXE boot asset is not a regular file: {path}")
            }
        }
    }
}

impl std::error::Error for PxeProxyDhcpError {}

impl From<io::Error> for PxeProxyDhcpError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<DhcpError> for PxeProxyDhcpError {
    fn from(error: DhcpError) -> Self {
        Self::Dhcp(error)
    }
}

/// Direct-client PXE ProxyDHCP responder on UDP/4011.
pub struct PxeProxyDhcpServer {
    socket: UdpSocket,
    bind_address: Ipv4Addr,
    server_identifier: Ipv4Addr,
    next_server: Ipv4Addr,
    asset_root: PathBuf,
    clients: PxeClientRegistry,
    rate_limiter: RequestRateLimiter,
}

impl PxeProxyDhcpServer {
    /// Binds the explicit server IPv4 address and verifies every allowlisted asset.
    ///
    /// Port 67 is rejected so this service cannot compete with the DHCP lease
    /// server. Port 0 is accepted for isolated tests; deployments use UDP/4011.
    pub fn bind(
        address: SocketAddr,
        server_identifier: Ipv4Addr,
        next_server: Ipv4Addr,
        asset_root: impl AsRef<Path>,
        clients: PxeClientRegistry,
    ) -> Result<Self, PxeProxyDhcpError> {
        let IpAddr::V4(bind_address) = address.ip() else {
            return Err(PxeProxyDhcpError::InvalidBindAddress);
        };
        if bind_address.is_unspecified()
            || bind_address.is_multicast()
            || bind_address == Ipv4Addr::BROADCAST
            || address.port() == DHCP_SERVER_PORT
            || (address.port() != 0 && address.port() != PXE_BOOT_SERVICE_PORT)
            || bind_address != server_identifier
        {
            return Err(PxeProxyDhcpError::InvalidBindAddress);
        }
        for ip in [server_identifier, next_server] {
            if ip.is_unspecified() || ip.is_multicast() || ip == Ipv4Addr::BROADCAST {
                return Err(PxeProxyDhcpError::InvalidServerAddress);
            }
        }
        if clients.is_empty() {
            return Err(PxeProxyDhcpError::NoClientProfiles);
        }

        let asset_root = fs::canonicalize(asset_root).map_err(PxeProxyDhcpError::Io)?;
        if !fs::metadata(&asset_root)?.is_dir() {
            return Err(PxeProxyDhcpError::AssetNotRegularFile(
                asset_root.display().to_string(),
            ));
        }
        for profile in clients.profiles.values() {
            verify_boot_asset(&asset_root, &profile.boot_file_name)?;
        }

        let socket = UdpSocket::bind(address)?;
        Ok(Self {
            socket,
            bind_address,
            server_identifier,
            next_server,
            asset_root,
            clients,
            rate_limiter: RequestRateLimiter::new(),
        })
    }

    /// Returns the actual UDP listener address.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    /// Receives and answers one allowlisted PXE Boot Server Discovery packet.
    ///
    /// Requests from any source other than UDP/68, requests with mismatched
    /// ciaddr/source IP, requests through a relay, malformed packets, and
    /// clients outside the allowlist are silently dropped.
    pub fn serve_next(&mut self) -> Result<bool, PxeProxyDhcpError> {
        let mut packet = [0_u8; MAX_DHCP_PACKET_BYTES + 1];
        let (length, peer) = self.socket.recv_from(&mut packet)?;
        if length > MAX_DHCP_PACKET_BYTES {
            return Ok(false);
        }
        let Some(reply) = self.prepare_reply(&packet[..length], peer) else {
            return Ok(false);
        };
        self.socket.send_to(&reply, peer)?;
        Ok(true)
    }

    /// Runs the UDP/4011 service until a socket error occurs.
    pub fn serve_forever(&mut self) -> Result<(), PxeProxyDhcpError> {
        loop {
            self.serve_next()?;
        }
    }

    fn prepare_reply(&mut self, packet: &[u8], peer: SocketAddr) -> Option<Vec<u8>> {
        let IpAddr::V4(peer_ip) = peer.ip() else {
            return None;
        };
        if peer.port() != DHCP_CLIENT_PORT
            || peer_ip.is_unspecified()
            || !self.rate_limiter.allow(peer_ip)
        {
            return None;
        }

        let request = DhcpV4Request::parse(packet).ok()?;
        if request.client_ip_address != peer_ip || !request.relay_agent_ip_address.is_unspecified()
        {
            return None;
        }

        let discovery: PxeBootServerRequest = request.pxe_boot_server_request().ok()??;
        if discovery.boot_item.is_credentials_request() {
            return None;
        }

        let profile = self
            .clients
            .resolve(&discovery.identity, discovery.boot_item)?;
        let reply_config = PxeBootServiceAckConfig {
            server_identifier: self.server_identifier,
            next_server: self.next_server,
            boot_file_name: profile.boot_file_name.clone(),
        };
        request.build_pxe_boot_server_ack(&reply_config).ok()
    }

    /// Returns the canonical TFTP asset root used to validate profile boot files.
    #[must_use]
    pub fn asset_root(&self) -> &Path {
        &self.asset_root
    }

    /// Returns the configured local unicast address.
    #[must_use]
    pub fn bind_address(&self) -> Ipv4Addr {
        self.bind_address
    }
}

fn verify_boot_asset(asset_root: &Path, filename: &str) -> Result<(), PxeProxyDhcpError> {
    validate_boot_file_name(filename)?;
    let resolved = asset_root.join(filename).canonicalize().map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            PxeProxyDhcpError::AssetNotFound(filename.to_owned())
        } else {
            PxeProxyDhcpError::Io(error)
        }
    })?;
    if !resolved.starts_with(asset_root) {
        return Err(PxeProxyDhcpError::AssetOutsideRoot(filename.to_owned()));
    }
    if !fs::metadata(&resolved)?.is_file() {
        return Err(PxeProxyDhcpError::AssetNotRegularFile(filename.to_owned()));
    }
    Ok(())
}

fn validate_boot_file_name(filename: &str) -> Result<(), PxeProxyDhcpError> {
    if filename.is_empty()
        || filename.len() > 127
        || !filename.is_ascii()
        || filename.contains('\\')
        || filename.contains(':')
        || filename.starts_with('/')
        || filename
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        || Path::new(filename)
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(PxeProxyDhcpError::InvalidBootFileName);
    }
    Ok(())
}

#[derive(Debug)]
struct RateWindow {
    started: Instant,
    count: u8,
}

struct RequestRateLimiter {
    clients: HashMap<Ipv4Addr, RateWindow>,
    global_started: Instant,
    global_count: u16,
}

impl RequestRateLimiter {
    fn new() -> Self {
        Self {
            clients: HashMap::new(),
            global_started: Instant::now(),
            global_count: 0,
        }
    }

    fn allow(&mut self, client: Ipv4Addr) -> bool {
        let now = Instant::now();
        if now.duration_since(self.global_started) >= RATE_WINDOW {
            self.global_started = now;
            self.global_count = 0;
        }
        if self.global_count >= MAX_REQUESTS_PER_SERVER_PER_SECOND {
            return false;
        }

        self.clients
            .retain(|_, window| now.duration_since(window.started) < RATE_WINDOW);
        if let Some(window) = self.clients.get_mut(&client) {
            if now.duration_since(window.started) >= RATE_WINDOW {
                window.started = now;
                window.count = 0;
            }
            if window.count >= MAX_REQUESTS_PER_CLIENT_PER_SECOND {
                return false;
            }
            window.count += 1;
        } else {
            if self.clients.len() >= MAX_RATE_LIMIT_ENTRIES {
                return false;
            }
            self.clients.insert(
                client,
                RateWindow {
                    started: now,
                    count: 1,
                },
            );
        }

        self.global_count += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{
        PxeClientProfile, PxeClientRegistry, PxeProxyDhcpError, PxeProxyDhcpServer,
        RequestRateLimiter,
    };
    use std::fs;
    use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct TestAssets {
        root: PathBuf,
    }

    impl TestAssets {
        fn new() -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let root =
                std::env::temp_dir().join(format!("rustdisk-pxebs-{}-{id}", std::process::id()));
            fs::create_dir_all(root.join("boot/uefi")).expect("create asset tree");
            fs::write(root.join("boot/uefi/bootx64.efi"), b"EFI boot artifact")
                .expect("write boot file");
            Self { root }
        }
    }

    impl Drop for TestAssets {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn profile() -> PxeClientProfile {
        PxeClientProfile {
            hardware_address: [0x02, 0, 0, 0, 0, 1],
            machine_guid: [
                0x10, 0x21, 0x32, 0x43, 0x54, 0x65, 0x76, 0x87, 0x98, 0xA9, 0xBA, 0xCB, 0xDC, 0xED,
                0xFE, 0x0F,
            ],
            supported_architectures: vec![9],
            boot_server_type: 0,
            boot_layer: 2,
            boot_file_name: "boot/uefi/bootx64.efi".to_owned(),
        }
    }

    fn registry() -> PxeClientRegistry {
        PxeClientRegistry::new(vec![profile()]).expect("valid client registry")
    }

    fn boot_server_request() -> Vec<u8> {
        let mut packet = vec![0_u8; 240];
        packet[0] = 1;
        packet[1] = 1;
        packet[2] = 6;
        packet[3] = 1;
        packet[4..8].copy_from_slice(&0xAABB_CCDD_u32.to_be_bytes());
        packet[8..10].copy_from_slice(&3_u16.to_be_bytes());
        packet[10..12].copy_from_slice(&0_u16.to_be_bytes());
        packet[12..16].copy_from_slice(&[192, 0, 2, 50]);
        packet[28..34].copy_from_slice(&[0x02, 0, 0, 0, 0, 1]);
        packet[236..240].copy_from_slice(&[99, 130, 83, 99]);

        let machine_guid = [
            0x10, 0x21, 0x32, 0x43, 0x54, 0x65, 0x76, 0x87, 0x98, 0xA9, 0xBA, 0xCB, 0xDC, 0xED,
            0xFE, 0x0F,
        ];
        let mut machine_identifier = vec![0];
        machine_identifier.extend_from_slice(&machine_guid);
        let boot_item = [0, 0, 0, 2];
        let vendor_options = [71, 4, 0, 0, 0, 2, 255];

        let options = [
            (53, vec![3]),
            (60, b"PXEClient:Arch:00009:UNDI:003016".to_vec()),
            (93, vec![0, 9]),
            (94, vec![1, 3, 16]),
            (97, machine_identifier),
            (43, vendor_options.to_vec()),
        ];
        for (code, value) in options {
            packet.push(code);
            packet.push(u8::try_from(value.len()).expect("test option fits in one byte"));
            packet.extend_from_slice(&value);
        }
        packet.push(255);
        packet
    }

    #[test]
    fn registry_resolves_exact_mac_guid_architecture_type_and_layer() {
        let profiles = registry();
        let request = crate::dhcp::DhcpV4Request::parse(&boot_server_request())
            .expect("parse PXE discovery request");
        let discovery = request
            .pxe_boot_server_request()
            .expect("parse PXE boot service request")
            .expect("PXE boot service request");
        assert!(
            profiles
                .resolve(&discovery.identity, discovery.boot_item)
                .is_some()
        );

        let mut wrong_mac = discovery.identity.clone();
        wrong_mac.hardware_address[5] = 2;
        assert!(profiles.resolve(&wrong_mac, discovery.boot_item).is_none());

        let mut wrong_guid = discovery.identity.clone();
        wrong_guid.machine_guid[15] ^= 1;
        assert!(profiles.resolve(&wrong_guid, discovery.boot_item).is_none());

        let mut wrong_architecture = discovery.identity.clone();
        wrong_architecture.architecture_types = vec![0];
        assert!(
            profiles
                .resolve(&wrong_architecture, discovery.boot_item)
                .is_none()
        );

        let mut wrong_layer = discovery.boot_item;
        wrong_layer.raw_layer = 1;
        assert!(profiles.resolve(&discovery.identity, wrong_layer).is_none());
    }

    #[test]
    fn registry_rejects_duplicates_invalid_mac_guid_architecture_and_paths() {
        let duplicate = profile();
        assert!(matches!(
            PxeClientRegistry::new(vec![duplicate.clone(), duplicate]),
            Err(PxeProxyDhcpError::DuplicateClientIdentity)
        ));

        let mut invalid = profile();
        invalid.hardware_address[0] = 0x01;
        assert!(matches!(
            PxeClientRegistry::new(vec![invalid]),
            Err(PxeProxyDhcpError::InvalidClientHardwareAddress)
        ));

        let mut invalid = profile();
        invalid.machine_guid = [0; 16];
        assert!(matches!(
            PxeClientRegistry::new(vec![invalid]),
            Err(PxeProxyDhcpError::InvalidClientMachineGuid)
        ));

        let mut invalid = profile();
        invalid.supported_architectures = vec![9, 9];
        assert!(matches!(
            PxeClientRegistry::new(vec![invalid]),
            Err(PxeProxyDhcpError::InvalidArchitectureList)
        ));

        let mut invalid = profile();
        invalid.boot_file_name = "../secret.efi".to_owned();
        assert!(matches!(
            PxeClientRegistry::new(vec![invalid]),
            Err(PxeProxyDhcpError::InvalidBootFileName)
        ));
    }

    #[test]
    fn bind_requires_specific_ipv4_4011_and_matching_server_identifier() {
        let assets = TestAssets::new();
        assert!(matches!(
            PxeProxyDhcpServer::bind(
                SocketAddr::from(([0, 0, 0, 0], 4011)),
                Ipv4Addr::new(0, 0, 0, 0),
                Ipv4Addr::new(192, 0, 2, 2),
                &assets.root,
                registry(),
            ),
            Err(PxeProxyDhcpError::InvalidBindAddress)
        ));
        assert!(matches!(
            PxeProxyDhcpServer::bind(
                SocketAddr::from(([127, 0, 0, 1], 67)),
                Ipv4Addr::LOCALHOST,
                Ipv4Addr::new(192, 0, 2, 2),
                &assets.root,
                registry(),
            ),
            Err(PxeProxyDhcpError::InvalidBindAddress)
        ));
        assert!(matches!(
            PxeProxyDhcpServer::bind(
                SocketAddr::from(([127, 0, 0, 1], 4011)),
                Ipv4Addr::new(127, 0, 0, 2),
                Ipv4Addr::new(127, 0, 0, 1),
                &assets.root,
                registry(),
            ),
            Err(PxeProxyDhcpError::InvalidBindAddress)
        ));
    }

    #[test]
    fn bind_rejects_missing_assets_and_symlink_escapes() {
        let assets = TestAssets::new();
        let mut missing = profile();
        missing.boot_file_name = "missing.efi".to_owned();
        let missing_registry =
            PxeClientRegistry::new(vec![missing]).expect("profile path is syntactically valid");
        assert!(matches!(
            PxeProxyDhcpServer::bind(
                SocketAddr::from(([127, 0, 0, 1], 4011)),
                Ipv4Addr::LOCALHOST,
                Ipv4Addr::LOCALHOST,
                &assets.root,
                missing_registry,
            ),
            Err(PxeProxyDhcpError::AssetNotFound(_))
        ));

        let outside = assets.root.with_extension("outside");
        fs::write(&outside, b"outside").expect("write outside file");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, assets.root.join("escape.efi"))
            .expect("create outside symlink");
        #[cfg(unix)]
        {
            let mut escaped = profile();
            escaped.boot_file_name = "escape.efi".to_owned();
            let escaped_registry =
                PxeClientRegistry::new(vec![escaped]).expect("valid escaped profile path");
            assert!(matches!(
                PxeProxyDhcpServer::bind(
                    SocketAddr::from(([127, 0, 0, 1], 4011)),
                    Ipv4Addr::LOCALHOST,
                    Ipv4Addr::LOCALHOST,
                    &assets.root,
                    escaped_registry,
                ),
                Err(PxeProxyDhcpError::AssetOutsideRoot(_))
            ));
        }
        let _ = fs::remove_file(outside);
    }

    #[test]
    fn only_allowlisted_direct_clients_receive_a_proxy_dhcp_ack() {
        let assets = TestAssets::new();
        let mut server = PxeProxyDhcpServer::bind(
            SocketAddr::from(([127, 0, 0, 1], 0)),
            Ipv4Addr::LOCALHOST,
            Ipv4Addr::LOCALHOST,
            &assets.root,
            registry(),
        )
        .expect("bind test ProxyDHCP");
        assert_eq!(
            server.local_addr().expect("listener address").ip(),
            Ipv4Addr::LOCALHOST
        );

        let request = boot_server_request();
        let reply = server
            .prepare_reply(&request, SocketAddr::from(([192, 0, 2, 50], 68)))
            .expect("allowlisted PXE request should receive an ACK");
        assert_eq!(reply[0], 2);
        assert_eq!(&reply[16..20], &[192, 0, 2, 50]);
        assert_eq!(&reply[20..24], &[127, 0, 0, 1]);
        assert_eq!(
            server.asset_root(),
            fs::canonicalize(&assets.root).expect("canonical TFTP root")
        );

        assert!(
            server
                .prepare_reply(&request, SocketAddr::from(([192, 0, 2, 51], 68)))
                .is_none()
        );
        assert!(
            server
                .prepare_reply(&request, SocketAddr::from(([192, 0, 2, 50], 4011)))
                .is_none()
        );

        let mut relayed_request = request.clone();
        relayed_request[24..28].copy_from_slice(&[192, 0, 2, 1]);
        assert!(
            server
                .prepare_reply(&relayed_request, SocketAddr::from(([192, 0, 2, 50], 68)))
                .is_none()
        );
    }

    #[test]
    fn rate_limiter_bounds_per_client_global_and_state_table() {
        let mut limiter = RequestRateLimiter::new();
        let client = Ipv4Addr::new(192, 0, 2, 50);
        for _ in 0..4 {
            assert!(limiter.allow(client));
        }
        assert!(!limiter.allow(client));

        let mut limited = RequestRateLimiter::new();
        for index in 1..=128_u16 {
            let ip = Ipv4Addr::from(index);
            assert!(limited.allow(ip));
        }
        assert!(!limited.allow(Ipv4Addr::new(198, 51, 100, 1)));
    }

    #[test]
    fn local_listener_does_not_bind_dhcp_server_port() {
        let socket =
            UdpSocket::bind(SocketAddr::from(([127, 0, 0, 1], 0))).expect("test UDP socket");
        assert_ne!(
            socket.local_addr().expect("local address").port(),
            DHCP_SERVER_PORT
        );
    }
}
