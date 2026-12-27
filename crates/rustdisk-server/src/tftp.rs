//! Read-only, interface-scoped TFTP service for RustDisk boot assets.
//!
//! The listener requires an explicit unicast IPv4 address. It never binds to
//! 0.0.0.0, serves only files contained by its canonical asset root, rejects
//! write requests, and bounds file size, concurrent transfers, packet size,
//! block size, and retransmissions. TFTP itself has no authentication or
//! encryption; only publish non-secret boot assets on a controlled network.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

const OP_RRQ: u16 = 1;
const OP_WRQ: u16 = 2;
const OP_DATA: u16 = 3;
const OP_ACK: u16 = 4;
const OP_ERROR: u16 = 5;
const OP_OACK: u16 = 6;

const ERROR_UNDEFINED: u16 = 0;
const ERROR_FILE_NOT_FOUND: u16 = 1;
const ERROR_ACCESS_VIOLATION: u16 = 2;
const ERROR_DISK_FULL: u16 = 3;
const ERROR_ILLEGAL_OPERATION: u16 = 4;
const ERROR_UNKNOWN_TRANSFER_ID: u16 = 5;
const ERROR_OPTION_NEGOTIATION: u16 = 8;

const MAX_REQUEST_BYTES: usize = 2048;
const DEFAULT_BLOCK_SIZE: usize = 512;
const MAX_BLOCK_SIZE: usize = 1468;
const DEFAULT_TIMEOUT_SECONDS: u64 = 2;
const MIN_TIMEOUT_SECONDS: u64 = 1;
const MAX_TIMEOUT_SECONDS: u64 = 5;
const MAX_RETRANSMISSIONS: usize = 5;
const MAX_CONCURRENT_TRANSFERS: usize = 32;

/// TFTP listener and bounded transfer service.
pub struct TftpServer {
    socket: UdpSocket,
    asset_root: PathBuf,
    max_file_size_bytes: u64,
    active_transfers: Arc<AtomicUsize>,
}

impl TftpServer {
    /// Binds to one explicit, unicast IPv4 address and canonicalizes the asset root.
    ///
    /// Wildcard, multicast, broadcast, and IPv6 bind addresses are rejected.
    /// The address must already be assigned to a local interface.
    pub fn bind(
        address: SocketAddr,
        asset_root: impl AsRef<Path>,
        max_file_size_bytes: u64,
    ) -> Result<Self, TftpError> {
        let IpAddr::V4(ip) = address.ip() else {
            return Err(TftpError::InvalidBindAddress);
        };
        if ip.is_unspecified() || ip.is_multicast() || ip == Ipv4Addr::BROADCAST {
            return Err(TftpError::InvalidBindAddress);
        }
        if max_file_size_bytes == 0 {
            return Err(TftpError::InvalidFileSizeLimit);
        }

        let asset_root = fs::canonicalize(asset_root).map_err(TftpError::Io)?;
        let metadata = fs::metadata(&asset_root).map_err(TftpError::Io)?;
        if !metadata.is_dir() {
            return Err(TftpError::AssetRootNotDirectory);
        }

        let socket = UdpSocket::bind(address).map_err(TftpError::Io)?;
        Ok(Self {
            socket,
            asset_root,
            max_file_size_bytes,
            active_transfers: Arc::new(AtomicUsize::new(0)),
        })
    }

    /// Returns the listener address selected by the operating system.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    /// Receives and dispatches one request. A valid read request runs in a bounded worker.
    ///
    /// Unsupported or malformed requests receive a TFTP ERROR packet and do
    /// not terminate the listener. Socket and worker-creation failures are returned.
    pub fn serve_next(&self) -> Result<(), TftpError> {
        let mut packet = [0_u8; MAX_REQUEST_BYTES + 1];
        let (length, peer) = self.socket.recv_from(&mut packet)?;
        if length > MAX_REQUEST_BYTES {
            send_error(
                &self.socket,
                peer,
                ERROR_ILLEGAL_OPERATION,
                "Request too large",
            )?;
            return Ok(());
        }

        let request = match parse_request(&packet[..length]) {
            Ok(request) => request,
            Err(_) => {
                send_error(
                    &self.socket,
                    peer,
                    ERROR_ILLEGAL_OPERATION,
                    "Malformed request",
                )?;
                return Ok(());
            }
        };

        if request.opcode == OP_WRQ {
            send_error(
                &self.socket,
                peer,
                ERROR_ACCESS_VIOLATION,
                "RustDisk TFTP is read-only",
            )?;
            return Ok(());
        }

        let Some(guard) = TransferGuard::try_acquire(Arc::clone(&self.active_transfers)) else {
            send_error(&self.socket, peer, ERROR_UNDEFINED, "Server is busy")?;
            return Ok(());
        };

        let listener_address = self.socket.local_addr()?;
        let transfer_socket = UdpSocket::bind(SocketAddr::new(listener_address.ip(), 0))?;
        let asset_root = self.asset_root.clone();
        let max_file_size_bytes = self.max_file_size_bytes;

        thread::Builder::new()
            .name("rustdisk-tftp-transfer".to_owned())
            .spawn(move || {
                let _guard = guard;
                if let Err(error) = serve_read_transfer(
                    transfer_socket,
                    peer,
                    &asset_root,
                    max_file_size_bytes,
                    request,
                ) {
                    eprintln!("RustDisk TFTP transfer ended: {error}");
                }
            })?;

        Ok(())
    }

    /// Runs the TFTP listener until a socket or worker-creation error occurs.
    pub fn serve_forever(&self) -> Result<(), TftpError> {
        loop {
            self.serve_next()?;
        }
    }

    /// Returns the current number of active transfer workers.
    #[must_use]
    pub fn active_transfers(&self) -> usize {
        self.active_transfers.load(Ordering::Acquire)
    }
}

#[derive(Debug)]
struct TftpRequest {
    opcode: u16,
    filename: String,
    options: BTreeMap<String, String>,
}

#[derive(Debug)]
pub enum TftpError {
    Io(io::Error),
    InvalidBindAddress,
    InvalidFileSizeLimit,
    AssetRootNotDirectory,
    MalformedRequest,
    InvalidFilename,
    AccessDenied,
    FileNotFound,
    NotRegularFile,
    FileTooLarge,
    InvalidOption(&'static str),
    InvalidAcknowledgement,
    RemoteError,
    TransferTimedOut,
}

impl std::fmt::Display for TftpError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            Self::Io(error) => return write!(formatter, "socket or file I/O failed: {error}"),
            Self::InvalidBindAddress => "bind address must be a specific unicast IPv4 address",
            Self::InvalidFileSizeLimit => "maximum file size must be greater than zero",
            Self::AssetRootNotDirectory => "TFTP asset root is not a directory",
            Self::MalformedRequest => "malformed TFTP request",
            Self::InvalidFilename => "invalid TFTP filename",
            Self::AccessDenied => "TFTP path is outside the approved asset root",
            Self::FileNotFound => "TFTP asset was not found",
            Self::NotRegularFile => "TFTP asset is not a regular file",
            Self::FileTooLarge => "TFTP asset exceeds the configured size limit",
            Self::InvalidOption(name) => return write!(formatter, "invalid TFTP option: {name}"),
            Self::InvalidAcknowledgement => "invalid TFTP acknowledgement",
            Self::RemoteError => "TFTP client returned an error",
            Self::TransferTimedOut => "TFTP transfer timed out after bounded retries",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for TftpError {}

impl From<io::Error> for TftpError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

struct TransferGuard {
    active: Arc<AtomicUsize>,
}

impl TransferGuard {
    fn try_acquire(active: Arc<AtomicUsize>) -> Option<Self> {
        loop {
            let current = active.load(Ordering::Acquire);
            if current >= MAX_CONCURRENT_TRANSFERS {
                return None;
            }
            if active
                .compare_exchange_weak(current, current + 1, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                return Some(Self { active });
            }
        }
    }
}

impl Drop for TransferGuard {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

fn parse_request(packet: &[u8]) -> Result<TftpRequest, TftpError> {
    if packet.len() < 6 || packet.len() > MAX_REQUEST_BYTES || packet.last() != Some(&0) {
        return Err(TftpError::MalformedRequest);
    }

    let opcode = u16::from_be_bytes([packet[0], packet[1]]);
    if opcode != OP_RRQ && opcode != OP_WRQ {
        return Err(TftpError::MalformedRequest);
    }

    let fields = packet[2..packet.len() - 1]
        .split(|byte| *byte == 0)
        .collect::<Vec<_>>();
    if fields.len() < 2 || fields.len() % 2 != 0 || fields.iter().any(|field| field.is_empty()) {
        return Err(TftpError::MalformedRequest);
    }

    let filename = std::str::from_utf8(fields[0])
        .map_err(|_| TftpError::MalformedRequest)?
        .to_owned();
    let mode = std::str::from_utf8(fields[1]).map_err(|_| TftpError::MalformedRequest)?;
    if !mode.eq_ignore_ascii_case("octet") {
        return Err(TftpError::MalformedRequest);
    }

    let mut options = BTreeMap::new();
    for pair in fields[2..].chunks_exact(2) {
        let name = std::str::from_utf8(pair[0])
            .map_err(|_| TftpError::MalformedRequest)?
            .to_ascii_lowercase();
        let value = std::str::from_utf8(pair[1])
            .map_err(|_| TftpError::MalformedRequest)?
            .to_owned();
        if name.is_empty() || value.is_empty() || options.insert(name, value).is_some() {
            return Err(TftpError::MalformedRequest);
        }
    }

    Ok(TftpRequest {
        opcode,
        filename,
        options,
    })
}

fn open_asset(
    asset_root: &Path,
    filename: &str,
    max_file_size_bytes: u64,
) -> Result<(File, u64), TftpError> {
    if filename.is_empty()
        || filename.contains('\0')
        || filename.contains('\\')
        || filename.contains(':')
        || filename.starts_with('/')
        || filename
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(TftpError::InvalidFilename);
    }

    let requested = Path::new(filename);
    if requested
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(TftpError::InvalidFilename);
    }

    let resolved =
        asset_root
            .join(requested)
            .canonicalize()
            .map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => TftpError::FileNotFound,
                io::ErrorKind::PermissionDenied => TftpError::AccessDenied,
                _ => TftpError::Io(error),
            })?;

    if !resolved.starts_with(asset_root) {
        return Err(TftpError::AccessDenied);
    }

    let metadata = fs::metadata(&resolved).map_err(TftpError::Io)?;
    if !metadata.is_file() {
        return Err(TftpError::NotRegularFile);
    }
    if metadata.len() > max_file_size_bytes {
        return Err(TftpError::FileTooLarge);
    }

    let file = File::open(resolved).map_err(TftpError::Io)?;
    Ok((file, metadata.len()))
}

#[derive(Debug)]
struct NegotiatedOptions {
    block_size: usize,
    timeout_seconds: u64,
    response: BTreeMap<String, String>,
}

fn negotiate_options(
    requested: &BTreeMap<String, String>,
    file_size_bytes: u64,
) -> Result<NegotiatedOptions, TftpError> {
    let mut block_size = DEFAULT_BLOCK_SIZE;
    let mut timeout_seconds = DEFAULT_TIMEOUT_SECONDS;
    let mut response = BTreeMap::new();

    if let Some(value) = requested.get("blksize") {
        let parsed = value
            .parse::<usize>()
            .map_err(|_| TftpError::InvalidOption("blksize"))?;
        if !(8..=MAX_BLOCK_SIZE).contains(&parsed) {
            return Err(TftpError::InvalidOption("blksize"));
        }
        block_size = parsed;
        response.insert("blksize".to_owned(), parsed.to_string());
    }

    if let Some(value) = requested.get("timeout") {
        let parsed = value
            .parse::<u64>()
            .map_err(|_| TftpError::InvalidOption("timeout"))?;
        if !(MIN_TIMEOUT_SECONDS..=MAX_TIMEOUT_SECONDS).contains(&parsed) {
            return Err(TftpError::InvalidOption("timeout"));
        }
        timeout_seconds = parsed;
        response.insert("timeout".to_owned(), parsed.to_string());
    }

    if let Some(value) = requested.get("tsize") {
        if value != "0" {
            return Err(TftpError::InvalidOption("tsize"));
        }
        response.insert("tsize".to_owned(), file_size_bytes.to_string());
    }

    Ok(NegotiatedOptions {
        block_size,
        timeout_seconds,
        response,
    })
}

fn serve_read_transfer(
    socket: UdpSocket,
    peer: SocketAddr,
    asset_root: &Path,
    max_file_size_bytes: u64,
    request: TftpRequest,
) -> Result<(), TftpError> {
    let (mut file, file_size) = match open_asset(asset_root, &request.filename, max_file_size_bytes)
    {
        Ok(asset) => asset,
        Err(error) => {
            let (code, message) = error_response(&error);
            send_error(&socket, peer, code, message)?;
            return Err(error);
        }
    };

    let options = match negotiate_options(&request.options, file_size) {
        Ok(options) => options,
        Err(error) => {
            let (code, message) = error_response(&error);
            send_error(&socket, peer, code, message)?;
            return Err(error);
        }
    };
    socket.set_read_timeout(Some(Duration::from_secs(options.timeout_seconds)))?;

    if !options.response.is_empty() {
        let packet = encode_oack(&options.response);
        send_and_wait_for_ack(&socket, peer, &packet, 0, options.timeout_seconds)?;
    }

    let mut block_number = 1_u16;
    loop {
        let (data, final_block) = read_file_block(&mut file, options.block_size)?;
        let mut packet = Vec::with_capacity(4 + data.len());
        packet.extend_from_slice(&OP_DATA.to_be_bytes());
        packet.extend_from_slice(&block_number.to_be_bytes());
        packet.extend_from_slice(&data);

        send_and_wait_for_ack(
            &socket,
            peer,
            &packet,
            block_number,
            options.timeout_seconds,
        )?;
        if final_block {
            return Ok(());
        }
        block_number = block_number.wrapping_add(1);
    }
}

fn read_file_block(file: &mut File, block_size: usize) -> Result<(Vec<u8>, bool), TftpError> {
    let mut data = vec![0_u8; block_size];
    let mut length = 0;
    while length < block_size {
        let read = file.read(&mut data[length..])?;
        if read == 0 {
            break;
        }
        length += read;
    }
    data.truncate(length);
    Ok((data, length < block_size))
}

fn send_and_wait_for_ack(
    socket: &UdpSocket,
    peer: SocketAddr,
    packet: &[u8],
    expected_block: u16,
    timeout_seconds: u64,
) -> Result<(), TftpError> {
    socket.set_read_timeout(Some(Duration::from_secs(timeout_seconds)))?;
    let mut response = [0_u8; MAX_REQUEST_BYTES];
    for _ in 0..=MAX_RETRANSMISSIONS {
        socket.send_to(packet, peer)?;
        loop {
            match socket.recv_from(&mut response) {
                Ok((_length, source)) if source != peer => {
                    let _ = send_error(
                        socket,
                        source,
                        ERROR_UNKNOWN_TRANSFER_ID,
                        "Unknown transfer ID",
                    );
                }
                Ok((length, _)) => {
                    if length >= 2 {
                        let opcode = u16::from_be_bytes([response[0], response[1]]);
                        if opcode == OP_ERROR {
                            return Err(TftpError::RemoteError);
                        }
                        if opcode == OP_ACK && length == 4 {
                            let block = u16::from_be_bytes([response[2], response[3]]);
                            if block == expected_block {
                                return Ok(());
                            }
                            if block == expected_block.wrapping_sub(1) {
                                break;
                            }
                        }
                    }
                    return Err(TftpError::InvalidAcknowledgement);
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    break;
                }
                Err(error) => return Err(TftpError::Io(error)),
            }
        }
    }
    Err(TftpError::TransferTimedOut)
}

fn encode_oack(options: &BTreeMap<String, String>) -> Vec<u8> {
    let mut packet = Vec::new();
    packet.extend_from_slice(&OP_OACK.to_be_bytes());
    for (name, value) in options {
        packet.extend_from_slice(name.as_bytes());
        packet.push(0);
        packet.extend_from_slice(value.as_bytes());
        packet.push(0);
    }
    packet
}

fn send_error(
    socket: &UdpSocket,
    peer: SocketAddr,
    code: u16,
    message: &str,
) -> Result<(), TftpError> {
    let mut packet = Vec::with_capacity(4 + message.len());
    packet.extend_from_slice(&OP_ERROR.to_be_bytes());
    packet.extend_from_slice(&code.to_be_bytes());
    packet.extend_from_slice(message.as_bytes());
    packet.push(0);
    socket.send_to(&packet, peer)?;
    Ok(())
}

fn error_response(error: &TftpError) -> (u16, &'static str) {
    match error {
        TftpError::FileNotFound => (ERROR_FILE_NOT_FOUND, "File not found"),
        TftpError::InvalidFilename | TftpError::AccessDenied | TftpError::NotRegularFile => {
            (ERROR_ACCESS_VIOLATION, "Access denied")
        }
        TftpError::FileTooLarge => (ERROR_DISK_FULL, "File exceeds configured limit"),
        TftpError::InvalidOption(_) => (ERROR_OPTION_NEGOTIATION, "Option negotiation failed"),
        TftpError::InvalidAcknowledgement => (ERROR_ILLEGAL_OPERATION, "Invalid acknowledgement"),
        _ => (ERROR_UNDEFINED, "Transfer failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ERROR_ACCESS_VIOLATION, OP_ERROR, OP_WRQ, TftpError, TftpServer, open_asset, parse_request,
    };
    use std::fs;
    use std::net::{SocketAddr, UdpSocket};
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct TestAssets {
        root: PathBuf,
    }

    impl TestAssets {
        fn new() -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let root =
                std::env::temp_dir().join(format!("rustdisk-tftp-{}-{id}", std::process::id()));
            fs::create_dir_all(&root).expect("create asset root");
            Self { root }
        }
    }

    impl Drop for TestAssets {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn rrq(filename: &str, options: &[(&str, &str)]) -> Vec<u8> {
        let mut request = Vec::from([0_u8, 1]);
        request.extend_from_slice(filename.as_bytes());
        request.extend_from_slice(b"\0octet\0");
        for (name, value) in options {
            request.extend_from_slice(name.as_bytes());
            request.push(0);
            request.extend_from_slice(value.as_bytes());
            request.push(0);
        }
        request
    }

    fn ack(block: u16) -> [u8; 4] {
        let mut packet = [0_u8; 4];
        packet[..2].copy_from_slice(&4_u16.to_be_bytes());
        packet[2..].copy_from_slice(&block.to_be_bytes());
        packet
    }

    fn wait_for_idle(server: &TftpServer) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while server.active_transfers() != 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(server.active_transfers(), 0, "transfer worker did not stop");
    }

    #[test]
    fn parses_octet_read_request_and_options() {
        let packet = rrq(
            "boot/efi/bootx64.efi",
            &[("blksize", "1024"), ("tsize", "0")],
        );
        let request = parse_request(&packet).expect("valid RRQ");
        assert_eq!(request.opcode, 1);
        assert_eq!(request.filename, "boot/efi/bootx64.efi");
        assert_eq!(
            request.options.get("blksize").map(String::as_str),
            Some("1024")
        );
        assert_eq!(request.options.get("tsize").map(String::as_str), Some("0"));
    }

    #[test]
    fn rejects_malformed_requests_duplicate_options_and_non_octet_modes() {
        assert!(parse_request(&[0, 1, b'x']).is_err());
        assert!(
            parse_request(&rrq("boot.efi", &[("blksize", "512"), ("BLKSIZE", "1024")])).is_err()
        );

        let mut netascii = Vec::from([0_u8, 1]);
        netascii.extend_from_slice(b"boot.efi\0netascii\0");
        assert!(parse_request(&netascii).is_err());
    }

    #[test]
    fn confines_assets_to_root_and_rejects_parent_and_windows_paths() {
        let assets = TestAssets::new();
        fs::write(assets.root.join("boot.efi"), b"boot").expect("write asset");
        let asset_root = fs::canonicalize(&assets.root).expect("canonicalize asset root");
        assert!(open_asset(&asset_root, "boot.efi", 16).is_ok());
        assert!(matches!(
            open_asset(&asset_root, "../boot.efi", 16),
            Err(TftpError::InvalidFilename)
        ));
        assert!(matches!(
            open_asset(&asset_root, "C:\\boot.efi", 16),
            Err(TftpError::InvalidFilename)
        ));

        let outside = assets.root.with_extension("outside");
        fs::write(&outside, b"outside").expect("write outside asset");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, assets.root.join("escape.efi"))
            .expect("create outside symlink");
        #[cfg(unix)]
        assert!(matches!(
            open_asset(&asset_root, "escape.efi", 16),
            Err(TftpError::AccessDenied)
        ));
        let _ = fs::remove_file(outside);
    }

    #[test]
    fn rejects_assets_above_configured_size_limit() {
        let assets = TestAssets::new();
        fs::write(assets.root.join("large.efi"), [0xAA; 32]).expect("write asset");
        let asset_root = fs::canonicalize(&assets.root).expect("canonicalize asset root");
        assert!(matches!(
            open_asset(&asset_root, "large.efi", 16),
            Err(TftpError::FileTooLarge)
        ));
    }

    #[test]
    fn binds_only_to_explicit_unicast_ipv4_address() {
        let assets = TestAssets::new();
        assert!(matches!(
            TftpServer::bind(SocketAddr::from(([0, 0, 0, 0], 0)), &assets.root, 1024),
            Err(TftpError::InvalidBindAddress)
        ));
    }

    #[test]
    fn serves_negotiated_read_with_oack_and_final_data_block() {
        let assets = TestAssets::new();
        fs::create_dir_all(assets.root.join("boot")).expect("create boot directory");
        fs::write(assets.root.join("boot/boot.efi"), vec![0xA5; 700]).expect("write asset");

        let server = Arc::new(
            TftpServer::bind(SocketAddr::from(([127, 0, 0, 1], 0)), &assets.root, 4096)
                .expect("bind TFTP"),
        );
        let address = server.local_addr().expect("server address");
        let server_worker = Arc::clone(&server);
        let dispatch = thread::spawn(move || server_worker.serve_next());

        let client =
            UdpSocket::bind(SocketAddr::from(([127, 0, 0, 1], 0))).expect("bind TFTP client");
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("set timeout");
        client
            .send_to(
                &rrq("boot/boot.efi", &[("blksize", "1024"), ("tsize", "0")]),
                address,
            )
            .expect("send RRQ");

        let mut response = [0_u8; 2048];
        let (length, transfer_id) = client.recv_from(&mut response).expect("receive OACK");
        assert_eq!(u16::from_be_bytes([response[0], response[1]]), 6);
        assert!(
            response[..length]
                .windows(8)
                .any(|value| value == b"blksize\0")
        );
        client.send_to(&ack(0), transfer_id).expect("ack OACK");

        let (length, source) = client.recv_from(&mut response).expect("receive DATA");
        assert_eq!(source, transfer_id);
        assert_eq!(u16::from_be_bytes([response[0], response[1]]), 3);
        assert_eq!(u16::from_be_bytes([response[2], response[3]]), 1);
        assert_eq!(&response[4..length], vec![0xA5; 700].as_slice());
        client.send_to(&ack(1), transfer_id).expect("ack DATA");

        dispatch
            .join()
            .expect("listener dispatch")
            .expect("serve next");
        wait_for_idle(&server);
    }

    #[test]
    fn exact_multiple_of_block_size_ends_with_zero_length_data_block() {
        let assets = TestAssets::new();
        fs::write(assets.root.join("exact.bin"), vec![0x5A; 512]).expect("write exact file");

        let server = Arc::new(
            TftpServer::bind(SocketAddr::from(([127, 0, 0, 1], 0)), &assets.root, 4096)
                .expect("bind TFTP"),
        );
        let address = server.local_addr().expect("server address");
        let server_worker = Arc::clone(&server);
        let dispatch = thread::spawn(move || server_worker.serve_next());

        let client =
            UdpSocket::bind(SocketAddr::from(([127, 0, 0, 1], 0))).expect("bind TFTP client");
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("set timeout");
        client
            .send_to(&rrq("exact.bin", &[]), address)
            .expect("send RRQ");

        let mut response = [0_u8; 2048];
        let (length, transfer_id) = client.recv_from(&mut response).expect("receive first DATA");
        assert_eq!(u16::from_be_bytes([response[0], response[1]]), 3);
        assert_eq!(u16::from_be_bytes([response[2], response[3]]), 1);
        assert_eq!(length, 516);
        client
            .send_to(&ack(1), transfer_id)
            .expect("ack first DATA");

        let (length, source) = client
            .recv_from(&mut response)
            .expect("receive empty final DATA");
        assert_eq!(source, transfer_id);
        assert_eq!(u16::from_be_bytes([response[0], response[1]]), 3);
        assert_eq!(u16::from_be_bytes([response[2], response[3]]), 2);
        assert_eq!(length, 4);
        client
            .send_to(&ack(2), transfer_id)
            .expect("ack final DATA");

        dispatch
            .join()
            .expect("listener dispatch")
            .expect("serve next");
        wait_for_idle(&server);
    }

    #[test]
    fn refuses_write_request_without_creating_a_file() {
        let assets = TestAssets::new();
        let server = TftpServer::bind(SocketAddr::from(([127, 0, 0, 1], 0)), &assets.root, 4096)
            .expect("bind TFTP");
        let address = server.local_addr().expect("server address");
        let server_worker = thread::spawn(move || server.serve_next());
        let client =
            UdpSocket::bind(SocketAddr::from(([127, 0, 0, 1], 0))).expect("bind TFTP client");
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("set timeout");
        let mut request = rrq("upload.bin", &[]);
        request[..2].copy_from_slice(&OP_WRQ.to_be_bytes());
        client.send_to(&request, address).expect("send WRQ");
        let mut response = [0_u8; 128];
        let (length, _) = client.recv_from(&mut response).expect("receive error");
        assert_eq!(u16::from_be_bytes([response[0], response[1]]), OP_ERROR);
        assert_eq!(
            u16::from_be_bytes([response[2], response[3]]),
            ERROR_ACCESS_VIOLATION
        );
        assert!(length > 4);
        assert!(!assets.root.join("upload.bin").exists());
        server_worker
            .join()
            .expect("listener dispatch")
            .expect("serve next");
    }
}
