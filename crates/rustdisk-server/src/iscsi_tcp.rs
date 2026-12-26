//! Loopback-only TCP transport for the initial iSCSI target prototype.
//!
//! This transport intentionally binds only to 127.0.0.1 because login currently
//! supports AuthMethod=None and no CHAP. It supports login, NOP-Out, Logout,
//! SCSI Command PDUs, bounded R2T/Data-Out write transfers, and segmented reads.
//! Header/Data digests, task management, and full recovery remain unsupported.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Condvar, Mutex};

use crate::chap::ChapAuthConfig;
use crate::iscsi::{IscsiPdu, IscsiStreamDecoder, PduError};
use crate::login::{LoginError, LoginPolicy, LoginSession};
use crate::scsi::{MAX_SCSI_TRANSFER_BYTES, ScsiResponse, ScsiSense, ScsiStatus, ScsiTarget};

const READ_BUFFER_BYTES: usize = 16 * 1024;
const MAX_FIRST_BURST_LENGTH: usize = 64 * 1024;
const MAX_BURST_LENGTH: usize = 256 * 1024;
const MAX_CONCURRENT_SESSIONS: usize = 32;
const MAX_ZERO_LENGTH_DATA_OUT_PDUS_PER_BURST: usize = 1024;

/// Loopback-only iSCSI TCP listener.
pub struct LoopbackIscsiListener {
    listener: TcpListener,
}

impl LoopbackIscsiListener {
    /// Binds an IPv4 loopback listener on the requested port.
    ///
    /// Pass zero to let the operating system choose an available port.
    pub fn bind(port: u16) -> io::Result<Self> {
        let listener = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port))?;
        Ok(Self { listener })
    }

    /// Returns the actual local socket address.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// Accepts one client and serves it until disconnect or protocol failure.
    ///
    /// A distinct ScsiTarget must be supplied for each client so that client
    /// overlays are not shared accidentally.
    pub fn serve_next(&self, target: ScsiTarget, policy: LoginPolicy) -> Result<(), IscsiTcpError> {
        let (stream, _) = self.listener.accept()?;
        serve_connection(stream, target, policy)
    }

    /// Runs the loopback service and handles up to 32 client sessions concurrently.
    ///
    /// Every accepted connection receives its own worker and initiator-specific
    /// SCSI target. A repeated InitiatorName cannot share an active overlay
    /// because the client journal is locked for the target's lifetime.
    pub fn serve_forever_with_registry(
        &self,
        policy: LoginPolicy,
        registry: Arc<crate::clients::ClientTargetRegistry>,
    ) -> Result<(), IscsiTcpError> {
        let active_sessions = Arc::new(ActiveSessionCounter::default());
        loop {
            let reservation = ActiveSessionGuard::acquire(Arc::clone(&active_sessions));
            let (stream, _) = self.listener.accept()?;
            let session_policy = policy.clone();
            let session_registry = Arc::clone(&registry);

            std::thread::Builder::new()
                .name("rustdisk-iscsi-session".to_owned())
                .spawn(move || {
                    let _reservation = reservation;
                    let result = serve_connection_with_target_factory(
                        stream,
                        session_policy,
                        move |initiator_name| {
                            session_registry
                                .open_target(initiator_name)
                                .map_err(|error| {
                                    IscsiTcpError::TargetInitialization(error.to_string())
                                })
                        },
                    );
                    if let Err(error) = result {
                        eprintln!("RustDisk iSCSI session ended: {error}");
                    }
                })?;
        }
    }

    /// Runs the multi-client loopback service with CHAP authentication.
    ///
    /// The CHAP policy is cloned into each worker. Target creation occurs only
    /// after that worker completes CHAP and operational login negotiation.
    pub fn serve_forever_with_chap_registry(
        &self,
        policy: LoginPolicy,
        authentication: ChapAuthConfig,
        registry: Arc<crate::clients::ClientTargetRegistry>,
    ) -> Result<(), IscsiTcpError> {
        let active_sessions = Arc::new(ActiveSessionCounter::default());
        loop {
            let reservation = ActiveSessionGuard::acquire(Arc::clone(&active_sessions));
            let (stream, _) = self.listener.accept()?;
            let session_policy = policy.clone();
            let session_authentication = authentication.clone();
            let session_registry = Arc::clone(&registry);

            std::thread::Builder::new()
                .name("rustdisk-iscsi-chap-session".to_owned())
                .spawn(move || {
                    let _reservation = reservation;
                    let result = serve_connection_with_chap_target_factory(
                        stream,
                        session_policy,
                        session_authentication,
                        move |initiator_name| {
                            session_registry
                                .open_target(initiator_name)
                                .map_err(|error| {
                                    IscsiTcpError::TargetInitialization(error.to_string())
                                })
                        },
                    );
                    if let Err(error) = result {
                        eprintln!("RustDisk CHAP iSCSI session ended: {error}");
                    }
                })?;
        }
    }

    /// Accepts one client and opens the overlay configured for its InitiatorName.
    pub fn serve_next_with_registry(
        &self,
        policy: LoginPolicy,
        registry: &crate::clients::ClientTargetRegistry,
    ) -> Result<(), IscsiTcpError> {
        self.serve_next_with_target_factory(policy, |initiator_name| {
            registry
                .open_target(initiator_name)
                .map_err(|error| IscsiTcpError::TargetInitialization(error.to_string()))
        })
    }

    /// Accepts one client and provisions its target after the initiator identity
    /// has completed unauthenticated loopback login negotiation.
    pub fn serve_next_with_target_factory<F>(
        &self,
        policy: LoginPolicy,
        target_factory: F,
    ) -> Result<(), IscsiTcpError>
    where
        F: FnOnce(&str) -> Result<ScsiTarget, IscsiTcpError>,
    {
        let (stream, _) = self.listener.accept()?;
        serve_connection_with_target_factory(stream, policy, target_factory)
    }

    /// Accepts one loopback client using CHAP authentication and provisions its
    /// isolated target only after authentication and operational negotiation.
    ///
    /// The listener remains bound to 127.0.0.1. This method does not enable LAN
    /// access; a protected credential provider and target ACL are still required.
    pub fn serve_next_with_chap_target_factory<F>(
        &self,
        policy: LoginPolicy,
        authentication: ChapAuthConfig,
        target_factory: F,
    ) -> Result<(), IscsiTcpError>
    where
        F: FnOnce(&str) -> Result<ScsiTarget, IscsiTcpError>,
    {
        let (stream, _) = self.listener.accept()?;
        serve_connection_with_chap_target_factory(stream, policy, authentication, target_factory)
    }
}

#[derive(Default)]
struct ActiveSessionCounter {
    active: Mutex<usize>,
    available: Condvar,
}

struct ActiveSessionGuard {
    counter: Arc<ActiveSessionCounter>,
}

impl ActiveSessionGuard {
    fn acquire(counter: Arc<ActiveSessionCounter>) -> Self {
        let mut active = counter
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while *active >= MAX_CONCURRENT_SESSIONS {
            active = counter
                .available
                .wait(active)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        *active += 1;
        drop(active);
        Self { counter }
    }
}

impl Drop for ActiveSessionGuard {
    fn drop(&mut self) {
        let mut active = self
            .counter
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *active = active.saturating_sub(1);
        self.counter.available.notify_one();
    }
}

/// Serves one already-accepted loopback TCP connection with a pre-opened target.
pub fn serve_connection(
    stream: TcpStream,
    target: ScsiTarget,
    policy: LoginPolicy,
) -> Result<(), IscsiTcpError> {
    serve_connection_with_target_factory(stream, policy, move |_| Ok(target))
}

/// Serves one connection and creates its isolated target after login identifies
/// the initiator. The factory is invoked at most once per connection.
pub fn serve_connection_with_target_factory<F>(
    stream: TcpStream,
    policy: LoginPolicy,
    target_factory: F,
) -> Result<(), IscsiTcpError>
where
    F: FnOnce(&str) -> Result<ScsiTarget, IscsiTcpError>,
{
    ensure_loopback_peer(&stream)?;
    if !policy.allow_unauthenticated_loopback {
        return Err(IscsiTcpError::Login(LoginError::AuthenticationRequired));
    }
    let login = LoginSession::new(policy.clone())?;
    serve_connection_with_login_factory(stream, policy, login, target_factory)
}

/// Serves one loopback TCP connection using CHAP authentication.
///
/// CHAP does not itself encrypt traffic. This entry point remains loopback-only
/// until a protected credential provider, target ACLs, and transport security
/// policy are complete.
pub fn serve_connection_with_chap_target_factory<F>(
    stream: TcpStream,
    policy: LoginPolicy,
    authentication: ChapAuthConfig,
    target_factory: F,
) -> Result<(), IscsiTcpError>
where
    F: FnOnce(&str) -> Result<ScsiTarget, IscsiTcpError>,
{
    ensure_loopback_peer(&stream)?;
    let login = LoginSession::new_with_chap(policy.clone(), authentication)?;
    serve_connection_with_login_factory(stream, policy, login, target_factory)
}

fn ensure_loopback_peer(stream: &TcpStream) -> Result<(), IscsiTcpError> {
    let peer = stream.peer_addr()?;
    if !peer.ip().is_loopback() {
        return Err(IscsiTcpError::NonLoopbackPeer);
    }
    Ok(())
}

fn serve_connection_with_login_factory<F>(
    mut stream: TcpStream,
    policy: LoginPolicy,
    mut login: LoginSession,
    target_factory: F,
) -> Result<(), IscsiTcpError>
where
    F: FnOnce(&str) -> Result<ScsiTarget, IscsiTcpError>,
{
    stream.set_nodelay(true)?;
    let maximum_data_segment_length = policy.max_recv_data_segment_length as usize;
    let mut incoming_pdus = IncomingPduBuffer::new(maximum_data_segment_length)?;
    let mut stat_sn = 0_u32;
    let mut expected_cmd_sn = 0_u32;
    let mut target: Option<ScsiTarget> = None;
    let mut target_factory = Some(target_factory);
    let mut next_transfer_tag = 1_u32;

    loop {
        let Some(pdu) = incoming_pdus.read_next(&mut stream)? else {
            return Ok(());
        };
        let opcode = pdu.header()[0] & 0x3F;
        match opcode {
            0x03 => {
                let response = login.handle_login_request(&pdu)?;
                if login.is_full_feature() && target.is_none() {
                    incoming_pdus.configure_write_limits(
                        login.first_burst_length() as usize,
                        login.max_burst_length() as usize,
                    );
                    let initiator_name =
                        login.initiator_name().ok_or(IscsiTcpError::NotLoggedIn)?;
                    let factory = target_factory.take().ok_or(IscsiTcpError::NotLoggedIn)?;
                    target = Some(factory(initiator_name)?);
                }
                stream.write_all(&response.encode()?)?;
                if login.is_full_feature() {
                    stat_sn = 1;
                    expected_cmd_sn = login.next_cmd_sn();
                }
            }
            0x01 => {
                if !login.is_full_feature() {
                    return Err(IscsiTcpError::NotLoggedIn);
                }
                let target = target.as_mut().ok_or(IscsiTcpError::NotLoggedIn)?;
                let next_cmd_sn = consume_command_sequence(&pdu, &mut expected_cmd_sn, stat_sn)?;
                let expected_length = u32::from_be_bytes(
                    pdu.header()[20..24]
                        .try_into()
                        .map_err(|_| IscsiTcpError::InvalidScsiCommand)?,
                ) as usize;
                let immediate_length = pdu.data_segment().len();
                let mut data_out = pdu.data_segment().to_vec();

                if pdu.header()[1] & 0x20 != 0
                    && pdu.header()[1] & 0x40 == 0
                    && expected_length <= MAX_SCSI_TRANSFER_BYTES
                    && immediate_length <= login.first_burst_length() as usize
                    && (login.immediate_data_enabled() || immediate_length == 0)
                    && immediate_length < expected_length
                {
                    data_out = incoming_pdus.receive_scsi_write_data(
                        &mut stream,
                        &pdu,
                        expected_length,
                        &mut stat_sn,
                        next_cmd_sn,
                        &mut next_transfer_tag,
                    )?;
                }

                let responses = handle_scsi_command(
                    target,
                    &pdu,
                    &data_out,
                    &mut stat_sn,
                    next_cmd_sn,
                    &login,
                )?;
                for response in responses {
                    stream.write_all(&response.encode()?)?;
                }
            }
            0x00 => {
                if !login.is_full_feature() {
                    return Err(IscsiTcpError::NotLoggedIn);
                }
                if pdu.header()[0] & 0x40 == 0 {
                    consume_command_sequence(&pdu, &mut expected_cmd_sn, stat_sn)?;
                }
                let response = make_nop_in(&pdu, stat_sn, expected_cmd_sn);
                stat_sn = stat_sn.wrapping_add(1);
                stream.write_all(&response.encode()?)?;
            }
            0x04 => {
                if !login.is_full_feature() {
                    return Err(IscsiTcpError::NotLoggedIn);
                }
                consume_command_sequence(&pdu, &mut expected_cmd_sn, stat_sn)?;
                let response = make_empty_text_response(&pdu, stat_sn, expected_cmd_sn);
                stat_sn = stat_sn.wrapping_add(1);
                stream.write_all(&response.encode()?)?;
            }
            0x06 => {
                if !login.is_full_feature() {
                    return Err(IscsiTcpError::NotLoggedIn);
                }
                consume_command_sequence(&pdu, &mut expected_cmd_sn, stat_sn)?;
                let response = make_logout_response(&pdu, stat_sn, expected_cmd_sn);
                stream.write_all(&response.encode()?)?;
                return Ok(());
            }
            other => return Err(IscsiTcpError::UnsupportedOpcode(other)),
        }
    }
}
struct IncomingPduBuffer {
    decoder: IscsiStreamDecoder,
    pending_pdus: VecDeque<IscsiPdu>,
    read_buffer: [u8; READ_BUFFER_BYTES],
    first_burst_length: usize,
    max_burst_length: usize,
}

impl IncomingPduBuffer {
    fn new(maximum_data_segment_length: usize) -> Result<Self, IscsiTcpError> {
        Ok(Self {
            decoder: IscsiStreamDecoder::new(maximum_data_segment_length)?,
            pending_pdus: VecDeque::new(),
            read_buffer: [0_u8; READ_BUFFER_BYTES],
            first_burst_length: MAX_FIRST_BURST_LENGTH,
            max_burst_length: MAX_BURST_LENGTH,
        })
    }

    fn configure_write_limits(&mut self, first_burst_length: usize, max_burst_length: usize) {
        self.first_burst_length = first_burst_length;
        self.max_burst_length = max_burst_length;
    }

    fn read_next(&mut self, stream: &mut TcpStream) -> Result<Option<IscsiPdu>, IscsiTcpError> {
        while self.pending_pdus.is_empty() {
            let read = stream.read(&mut self.read_buffer)?;
            if read == 0 {
                return Ok(None);
            }
            self.pending_pdus
                .extend(self.decoder.push(&self.read_buffer[..read])?);
        }
        Ok(self.pending_pdus.pop_front())
    }

    fn receive_scsi_write_data(
        &mut self,
        stream: &mut TcpStream,
        command: &IscsiPdu,
        expected_length: usize,
        stat_sn: &mut u32,
        next_cmd_sn: u32,
        next_transfer_tag: &mut u32,
    ) -> Result<Vec<u8>, IscsiTcpError> {
        if expected_length > MAX_SCSI_TRANSFER_BYTES
            || command.data_segment().len() > self.first_burst_length
            || command.data_segment().len() > expected_length
        {
            return Err(IscsiTcpError::InvalidScsiCommand);
        }

        let mut output = Vec::with_capacity(expected_length);
        output.extend_from_slice(command.data_segment());
        let mut r2t_sn = 0_u32;

        while output.len() < expected_length {
            let burst_length = (expected_length - output.len()).min(self.max_burst_length);
            let transfer_tag = *next_transfer_tag;
            *next_transfer_tag = next_transfer_tag.wrapping_add(1);
            if *next_transfer_tag == u32::MAX {
                *next_transfer_tag = 0;
            }

            let mut r2t = IscsiPdu::new(0x31); // Ready To Transfer.
            r2t.header_mut()[1] = 0x80;
            r2t.header_mut()[8..16].copy_from_slice(&command.header()[8..16]);
            r2t.header_mut()[16..20].copy_from_slice(&command.header()[16..20]);
            r2t.header_mut()[20..24].copy_from_slice(&transfer_tag.to_be_bytes());
            r2t.header_mut()[24..28].copy_from_slice(&stat_sn.to_be_bytes());
            r2t.header_mut()[28..32].copy_from_slice(&next_cmd_sn.to_be_bytes());
            r2t.header_mut()[32..36].copy_from_slice(&next_cmd_sn.to_be_bytes());
            r2t.header_mut()[36..40].copy_from_slice(&r2t_sn.to_be_bytes());
            r2t.header_mut()[40..44].copy_from_slice(
                &u32::try_from(output.len())
                    .map_err(|_| IscsiTcpError::SequenceOverflow)?
                    .to_be_bytes(),
            );
            r2t.header_mut()[44..48].copy_from_slice(
                &u32::try_from(burst_length)
                    .map_err(|_| IscsiTcpError::SequenceOverflow)?
                    .to_be_bytes(),
            );
            // RFC 7143 Section 11.8.3: R2T carries the next StatSN but does
            // not advance the connection's StatSN.
            stream.write_all(&r2t.encode()?)?;

            let mut burst_received = 0_usize;
            let mut data_sn = 0_u32;
            let mut zero_length_pdus = 0_usize;
            while burst_received < burst_length {
                let data_out = self
                    .read_next(stream)?
                    .ok_or(IscsiTcpError::UnexpectedEndOfDataOut)?;
                validate_data_out_pdu(&data_out, command, transfer_tag)?;
                let header = data_out.header();

                // output already includes every accepted Data-Out segment,
                // so its current length is the absolute next command-buffer offset.
                validate_data_out_sequence(&data_out, *stat_sn, data_sn, output.len())?;

                let segment_length = data_out.data_segment().len();
                let remaining = burst_length - burst_received;
                if segment_length > remaining {
                    return Err(IscsiTcpError::InvalidDataOut);
                }
                if segment_length == 0 {
                    zero_length_pdus += 1;
                    if zero_length_pdus > MAX_ZERO_LENGTH_DATA_OUT_PDUS_PER_BURST {
                        return Err(IscsiTcpError::InvalidDataOut);
                    }
                }
                burst_received += segment_length;
                let final_segment = header[1] & 0x80 != 0;
                if final_segment != (burst_received == burst_length) {
                    return Err(IscsiTcpError::InvalidDataOut);
                }

                output.extend_from_slice(data_out.data_segment());
                data_sn = data_sn.wrapping_add(1);
            }

            r2t_sn = r2t_sn.wrapping_add(1);
        }

        Ok(output)
    }
}

fn handle_scsi_command(
    target: &mut ScsiTarget,
    request: &IscsiPdu,
    data_out: &[u8],
    stat_sn: &mut u32,
    next_cmd_sn: u32,
    login: &LoginSession,
) -> Result<Vec<IscsiPdu>, IscsiTcpError> {
    let header = request.header();
    if header[0] & 0x40 != 0 || header[1] & 0x80 == 0 {
        return Err(IscsiTcpError::InvalidScsiCommand);
    }
    if header[8..16].iter().any(|byte| *byte != 0) {
        return Err(IscsiTcpError::UnsupportedLun);
    }

    let read = header[1] & 0x40 != 0;
    let write = header[1] & 0x20 != 0;
    if read && write {
        return Err(IscsiTcpError::InvalidScsiCommand);
    }
    let expected_length = u32::from_be_bytes(
        header[20..24]
            .try_into()
            .map_err(|_| IscsiTcpError::InvalidScsiCommand)?,
    ) as usize;
    let cdb = &header[32..48];

    let response = if write {
        if expected_length > MAX_SCSI_TRANSFER_BYTES
            || request.data_segment().len() > login.first_burst_length() as usize
            || (!login.immediate_data_enabled() && !request.data_segment().is_empty())
            || data_out.len() != expected_length
        {
            check_condition(0x05, 0x1A, 0x00)
        } else {
            target.execute(cdb, data_out)
        }
    } else if read {
        if !request.data_segment().is_empty() {
            check_condition(0x05, 0x24, 0x00)
        } else {
            target.execute(cdb, &[])
        }
    } else if expected_length != 0 || !request.data_segment().is_empty() {
        check_condition(0x05, 0x24, 0x00)
    } else {
        target.execute(cdb, &[])
    };

    if response.status == ScsiStatus::CheckCondition {
        let sense = encode_sense(response.sense.unwrap_or(ScsiSense {
            key: 0x04,
            asc: 0x44,
            ascq: 0x00,
        }));
        let mut pdu = scsi_response_pdu(request, 0x02, *stat_sn, next_cmd_sn);
        pdu.set_data_segment(sense);
        *stat_sn = stat_sn.wrapping_add(1);
        return Ok(vec![pdu]);
    }

    if read {
        if response.data.len() > expected_length {
            let sense = encode_sense(ScsiSense {
                key: 0x05,
                asc: 0x24,
                ascq: 0x00,
            });
            let mut pdu = scsi_response_pdu(request, 0x02, *stat_sn, next_cmd_sn);
            pdu.set_data_segment(sense);
            *stat_sn = stat_sn.wrapping_add(1);
            return Ok(vec![pdu]);
        }
        if response.data.is_empty() {
            let mut pdu = scsi_response_pdu(request, 0x00, *stat_sn, next_cmd_sn);
            if expected_length > 0 {
                pdu.header_mut()[1] |= 0x02;
                pdu.header_mut()[44..48].copy_from_slice(
                    &u32::try_from(expected_length)
                        .map_err(|_| IscsiTcpError::SequenceOverflow)?
                        .to_be_bytes(),
                );
            }
            *stat_sn = stat_sn.wrapping_add(1);
            return Ok(vec![pdu]);
        }
    } else if !response.data.is_empty() {
        let pdu = scsi_response_pdu(request, 0x02, *stat_sn, next_cmd_sn);
        *stat_sn = stat_sn.wrapping_add(1);
        return Ok(vec![pdu]);
    } else {
        let pdu = scsi_response_pdu(request, 0x00, *stat_sn, next_cmd_sn);
        *stat_sn = stat_sn.wrapping_add(1);
        return Ok(vec![pdu]);
    }

    let data = &response.data;
    let residual = expected_length.saturating_sub(data.len());
    let mut pdus = Vec::new();
    let mut offset = 0_usize;
    let mut data_sn = 0_u32;
    while offset < data.len() {
        let end =
            (offset + login.initiator_max_recv_data_segment_length() as usize).min(data.len());
        let final_segment = end == data.len();
        let mut pdu = IscsiPdu::new(0x25); // Data-In.
        pdu.header_mut()[1] = if final_segment {
            0x80 | 0x01 | if residual > 0 { 0x02 } else { 0 }
        } else {
            0x00
        };
        pdu.header_mut()[3] = 0x00;
        pdu.header_mut()[8..16].copy_from_slice(&header[8..16]);
        pdu.header_mut()[16..20].copy_from_slice(&header[16..20]);
        pdu.header_mut()[20..24].copy_from_slice(&u32::MAX.to_be_bytes());
        if final_segment {
            pdu.header_mut()[24..28].copy_from_slice(&stat_sn.to_be_bytes());
            pdu.header_mut()[28..32].copy_from_slice(&next_cmd_sn.to_be_bytes());
            pdu.header_mut()[32..36].copy_from_slice(&next_cmd_sn.to_be_bytes());
        }
        pdu.header_mut()[36..40].copy_from_slice(&data_sn.to_be_bytes());
        pdu.header_mut()[40..44].copy_from_slice(
            &u32::try_from(offset)
                .map_err(|_| IscsiTcpError::SequenceOverflow)?
                .to_be_bytes(),
        );
        if final_segment {
            pdu.header_mut()[44..48].copy_from_slice(
                &u32::try_from(residual)
                    .map_err(|_| IscsiTcpError::SequenceOverflow)?
                    .to_be_bytes(),
            );
        }
        pdu.set_data_segment(data[offset..end].to_vec());
        pdus.push(pdu);
        offset = end;
        data_sn = data_sn.wrapping_add(1);
    }
    *stat_sn = stat_sn.wrapping_add(1);
    Ok(pdus)
}

fn scsi_response_pdu(request: &IscsiPdu, status: u8, stat_sn: u32, next_cmd_sn: u32) -> IscsiPdu {
    let mut pdu = IscsiPdu::new(0x21); // SCSI Response.
    pdu.header_mut()[1] = 0x80;
    pdu.header_mut()[3] = status;
    pdu.header_mut()[8..16].copy_from_slice(&request.header()[8..16]);
    pdu.header_mut()[16..20].copy_from_slice(&request.header()[16..20]);
    pdu.header_mut()[24..28].copy_from_slice(&stat_sn.to_be_bytes());
    pdu.header_mut()[28..32].copy_from_slice(&next_cmd_sn.to_be_bytes());
    pdu.header_mut()[32..36].copy_from_slice(&next_cmd_sn.to_be_bytes());
    pdu
}

fn encode_sense(sense: ScsiSense) -> Vec<u8> {
    let mut data = vec![0_u8; 18];
    data[0] = 0x70;
    data[2] = sense.key;
    data[7] = 10;
    data[12] = sense.asc;
    data[13] = sense.ascq;
    data
}

fn check_condition(key: u8, asc: u8, ascq: u8) -> ScsiResponse {
    ScsiResponse {
        status: ScsiStatus::CheckCondition,
        data: Vec::new(),
        sense: Some(ScsiSense { key, asc, ascq }),
    }
}

fn make_nop_in(request: &IscsiPdu, stat_sn: u32, next_cmd_sn: u32) -> IscsiPdu {
    let mut response = IscsiPdu::new(0x20); // NOP-In.
    response.header_mut()[1] = 0x80;
    response.header_mut()[8..16].copy_from_slice(&request.header()[8..16]);
    response.header_mut()[16..20].copy_from_slice(&request.header()[16..20]);
    response.header_mut()[20..24].copy_from_slice(&u32::MAX.to_be_bytes());
    response.header_mut()[24..28].copy_from_slice(&stat_sn.to_be_bytes());
    response.header_mut()[28..32].copy_from_slice(&next_cmd_sn.to_be_bytes());
    response.header_mut()[32..36].copy_from_slice(&next_cmd_sn.to_be_bytes());
    response
}

fn consume_command_sequence(
    request: &IscsiPdu,
    expected_cmd_sn: &mut u32,
    stat_sn: u32,
) -> Result<u32, IscsiTcpError> {
    let cmd_sn = u32::from_be_bytes(
        request.header()[24..28]
            .try_into()
            .map_err(|_| IscsiTcpError::InvalidScsiCommand)?,
    );
    if cmd_sn != *expected_cmd_sn {
        return Err(IscsiTcpError::InvalidCommandSequence {
            expected: *expected_cmd_sn,
            actual: cmd_sn,
        });
    }
    let exp_stat_sn = u32::from_be_bytes(
        request.header()[28..32]
            .try_into()
            .map_err(|_| IscsiTcpError::InvalidScsiCommand)?,
    );
    if serial_number_is_after(exp_stat_sn, stat_sn) {
        return Err(IscsiTcpError::InvalidStatSequence {
            maximum: stat_sn,
            actual: exp_stat_sn,
        });
    }
    // CmdSN is a 32-bit serial number; the next value after MAX is zero.
    let next_cmd_sn = cmd_sn.wrapping_add(1);
    *expected_cmd_sn = next_cmd_sn;
    Ok(next_cmd_sn)
}

/// Compares 32-bit iSCSI sequence numbers using serial-number arithmetic.
fn serial_number_is_after(candidate: u32, reference: u32) -> bool {
    (candidate.wrapping_sub(reference) as i32) > 0
}

fn validate_data_out_pdu(
    data_out: &IscsiPdu,
    command: &IscsiPdu,
    transfer_tag: u32,
) -> Result<(), IscsiTcpError> {
    let header = data_out.header();
    if header[0] & 0xC0 != 0
        || header[0] & 0x3F != 0x05
        || header[1] & 0x7F != 0
        || !data_out.additional_header().is_empty()
        || header[8..16] != command.header()[8..16]
        || header[16..20] != command.header()[16..20]
        || header[20..24] != transfer_tag.to_be_bytes()
        || header[24..28].iter().any(|byte| *byte != 0)
        || header[32..36].iter().any(|byte| *byte != 0)
        || header[44..48].iter().any(|byte| *byte != 0)
    {
        return Err(IscsiTcpError::InvalidDataOut);
    }
    Ok(())
}

fn validate_data_out_sequence(
    data_out: &IscsiPdu,
    stat_sn: u32,
    expected_data_sn: u32,
    expected_offset: usize,
) -> Result<(), IscsiTcpError> {
    let header = data_out.header();
    let exp_stat_sn = u32::from_be_bytes(
        header[28..32]
            .try_into()
            .map_err(|_| IscsiTcpError::InvalidDataOut)?,
    );
    if serial_number_is_after(exp_stat_sn, stat_sn) {
        return Err(IscsiTcpError::InvalidStatSequence {
            maximum: stat_sn,
            actual: exp_stat_sn,
        });
    }

    let actual_data_sn = u32::from_be_bytes(
        header[36..40]
            .try_into()
            .map_err(|_| IscsiTcpError::InvalidDataOut)?,
    );
    if actual_data_sn != expected_data_sn {
        return Err(IscsiTcpError::InvalidDataOutSequence {
            expected: expected_data_sn,
            actual: actual_data_sn,
        });
    }

    let actual_offset = u32::from_be_bytes(
        header[40..44]
            .try_into()
            .map_err(|_| IscsiTcpError::InvalidDataOut)?,
    ) as usize;
    if actual_offset != expected_offset {
        return Err(IscsiTcpError::InvalidDataOutOffset {
            expected: expected_offset,
            actual: actual_offset,
        });
    }

    Ok(())
}

fn make_empty_text_response(request: &IscsiPdu, stat_sn: u32, next_cmd_sn: u32) -> IscsiPdu {
    let mut response = IscsiPdu::new(0x24); // Text Response.
    response.header_mut()[1] = 0x80;
    response.header_mut()[16..20].copy_from_slice(&request.header()[16..20]);
    response.header_mut()[24..28].copy_from_slice(&stat_sn.to_be_bytes());
    response.header_mut()[28..32].copy_from_slice(&next_cmd_sn.to_be_bytes());
    response.header_mut()[32..36].copy_from_slice(&next_cmd_sn.to_be_bytes());
    response
}

fn make_logout_response(request: &IscsiPdu, stat_sn: u32, next_cmd_sn: u32) -> IscsiPdu {
    let mut response = IscsiPdu::new(0x26); // Logout Response.
    response.header_mut()[1] = 0x80;
    response.header_mut()[16..20].copy_from_slice(&request.header()[16..20]);
    response.header_mut()[24..28].copy_from_slice(&stat_sn.to_be_bytes());
    response.header_mut()[28..32].copy_from_slice(&next_cmd_sn.to_be_bytes());
    response.header_mut()[32..36].copy_from_slice(&next_cmd_sn.to_be_bytes());
    response
}

/// Errors returned by the initial loopback iSCSI TCP service.
#[derive(Debug)]
pub enum IscsiTcpError {
    /// Socket I/O failed.
    Io(io::Error),
    /// PDU framing failed.
    Pdu(PduError),
    /// Login negotiation failed.
    Login(LoginError),
    /// The peer is not a loopback address.
    NonLoopbackPeer,
    /// A SCSI command arrived before login completed.
    NotLoggedIn,
    /// The command referenced a nonzero LUN.
    UnsupportedLun,
    /// SCSI command flags or fields are invalid for this profile.
    InvalidScsiCommand,
    /// An unsupported initiator opcode was received.
    UnsupportedOpcode(u8),
    /// The peer disconnected before completing a solicited data-out transfer.
    UnexpectedEndOfDataOut,
    /// A Data-Out PDU did not match the active R2T request.
    InvalidDataOut,
    /// A Data-Out PDU had an unexpected DataSN.
    InvalidDataOutSequence {
        /// DataSN expected for the active R2T.
        expected: u32,
        /// DataSN supplied by the initiator.
        actual: u32,
    },
    /// A Data-Out PDU had an unexpected buffer offset.
    InvalidDataOutOffset {
        /// Buffer offset expected by the target.
        expected: usize,
        /// Buffer offset supplied by the initiator.
        actual: usize,
    },
    /// A sequence counter or target provisioning operation failed.
    SequenceOverflow,
    /// The target could not be provisioned for the logged-in initiator.
    TargetInitialization(String),
    /// Initiator CmdSN did not match the next expected command.
    InvalidCommandSequence {
        /// Next CmdSN expected by the target.
        expected: u32,
        /// CmdSN supplied by the initiator.
        actual: u32,
    },
    /// Initiator acknowledged a StatSN that the target has not sent.
    InvalidStatSequence {
        /// Next StatSN available from the target.
        maximum: u32,
        /// ExpStatSN supplied by the initiator.
        actual: u32,
    },
}

impl From<io::Error> for IscsiTcpError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<PduError> for IscsiTcpError {
    fn from(value: PduError) -> Self {
        Self::Pdu(value)
    }
}

impl From<LoginError> for IscsiTcpError {
    fn from(value: LoginError) -> Self {
        Self::Login(value)
    }
}

impl std::fmt::Display for IscsiTcpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "iSCSI TCP error: {self:?}")
    }
}

impl std::error::Error for IscsiTcpError {}

#[cfg(test)]
mod tests {
    use super::LoopbackIscsiListener;
    use crate::chap::{
        ChapAuthConfig, ChapCredentialStore, ChapSecret, chap_md5_response, decode_binary_value,
        encode_binary_value,
    };
    use crate::iscsi::{IscsiPdu, IscsiStreamDecoder};
    use crate::login::LoginPolicy;
    use crate::scsi::ScsiTarget;
    use rustdisk_image::cow::{CowDisk, OverlayMode};
    use std::fs;
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct Files {
        base: PathBuf,
        overlay: PathBuf,
        journal: PathBuf,
    }

    impl Files {
        fn new() -> Self {
            Self::with_capacity(4096)
        }

        fn with_capacity(capacity: usize) -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let stem = format!("rustdisk-iscsi-tcp-{}-{id}", std::process::id());
            let root = std::env::temp_dir();
            let base = root.join(format!("{stem}.base"));
            let overlay = root.join(format!("{stem}.overlay"));
            let journal = root.join(format!("{stem}.journal"));
            fs::write(&base, vec![0x22; capacity]).expect("create base image");
            Self {
                base,
                overlay,
                journal,
            }
        }

        fn target(&self) -> ScsiTarget {
            ScsiTarget::new(
                CowDisk::open(
                    &self.base,
                    &self.overlay,
                    &self.journal,
                    512,
                    OverlayMode::Persistent,
                )
                .expect("open COW disk"),
            )
        }
    }

    impl Drop for Files {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.base);
            let _ = fs::remove_file(&self.overlay);
            let _ = fs::remove_file(&self.journal);
        }
    }

    fn read_pdu(stream: &mut TcpStream) -> IscsiPdu {
        let mut decoder =
            IscsiStreamDecoder::new(MAX_DATA_SEGMENT_LENGTH_FOR_TEST).expect("create test decoder");
        let mut buffer = [0_u8; 4096];
        loop {
            let count = stream.read(&mut buffer).expect("read response");
            assert_ne!(count, 0);
            let pdus = decoder.push(&buffer[..count]).expect("decode response");
            if let Some(pdu) = pdus.into_iter().next() {
                return pdu;
            }
        }
    }

    const MAX_DATA_SEGMENT_LENGTH_FOR_TEST: usize = 256 * 1024;

    fn read_pdus(stream: &mut TcpStream, expected: usize) -> Vec<IscsiPdu> {
        let mut decoder =
            IscsiStreamDecoder::new(MAX_DATA_SEGMENT_LENGTH_FOR_TEST).expect("create test decoder");
        let mut buffer = [0_u8; 4096];
        let mut pdus = Vec::with_capacity(expected);
        while pdus.len() < expected {
            let count = stream.read(&mut buffer).expect("read response segments");
            assert_ne!(count, 0);
            pdus.extend(
                decoder
                    .push(&buffer[..count])
                    .expect("decode response segments"),
            );
        }
        assert_eq!(pdus.len(), expected);
        pdus
    }

    fn login_request(stage: u8, next_stage: u8, text: &str) -> IscsiPdu {
        let mut pdu = IscsiPdu::new(0x03);
        pdu.header_mut()[1] = 0x80 | (stage << 2) | next_stage;
        pdu.header_mut()[8..14].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
        pdu.header_mut()[16..20].copy_from_slice(&9_u32.to_be_bytes());
        pdu.header_mut()[24..28].copy_from_slice(&10_u32.to_be_bytes());
        pdu.set_data_segment(text.as_bytes().to_vec());
        pdu
    }

    #[test]
    fn data_out_header_validation_rejects_reserved_fields_and_unexpected_ahs() {
        let mut command = IscsiPdu::new(0x01);
        command.header_mut()[16..20].copy_from_slice(&7_u32.to_be_bytes());
        let mut data_out = IscsiPdu::new(0x05);
        data_out.header_mut()[16..20].copy_from_slice(&7_u32.to_be_bytes());
        data_out.header_mut()[20..24].copy_from_slice(&9_u32.to_be_bytes());

        assert!(super::validate_data_out_pdu(&data_out, &command, 9).is_ok());

        data_out.header_mut()[24] = 1;
        assert!(matches!(
            super::validate_data_out_pdu(&data_out, &command, 9),
            Err(super::IscsiTcpError::InvalidDataOut)
        ));
        data_out.header_mut()[24] = 0;

        data_out.header_mut()[32] = 1;
        assert!(matches!(
            super::validate_data_out_pdu(&data_out, &command, 9),
            Err(super::IscsiTcpError::InvalidDataOut)
        ));
        data_out.header_mut()[32] = 0;

        data_out.header_mut()[44] = 1;
        assert!(matches!(
            super::validate_data_out_pdu(&data_out, &command, 9),
            Err(super::IscsiTcpError::InvalidDataOut)
        ));
        data_out.header_mut()[44] = 0;

        data_out.set_additional_header(vec![0; 4]);
        assert!(matches!(
            super::validate_data_out_pdu(&data_out, &command, 9),
            Err(super::IscsiTcpError::InvalidDataOut)
        ));
    }

    #[test]
    fn data_out_header_validation_rejects_wrong_opcode_flags_and_transfer_tag() {
        let mut command = IscsiPdu::new(0x01);
        command.header_mut()[16..20].copy_from_slice(&7_u32.to_be_bytes());
        let mut data_out = IscsiPdu::new(0x05);
        data_out.header_mut()[16..20].copy_from_slice(&7_u32.to_be_bytes());
        data_out.header_mut()[20..24].copy_from_slice(&9_u32.to_be_bytes());

        data_out.header_mut()[0] |= 0x80;
        assert!(matches!(
            super::validate_data_out_pdu(&data_out, &command, 9),
            Err(super::IscsiTcpError::InvalidDataOut)
        ));
        data_out.header_mut()[0] = 0x05;

        data_out.header_mut()[1] = 0x01;
        assert!(matches!(
            super::validate_data_out_pdu(&data_out, &command, 9),
            Err(super::IscsiTcpError::InvalidDataOut)
        ));
        data_out.header_mut()[1] = 0;

        data_out.header_mut()[20..24].copy_from_slice(&10_u32.to_be_bytes());
        assert!(matches!(
            super::validate_data_out_pdu(&data_out, &command, 9),
            Err(super::IscsiTcpError::InvalidDataOut)
        ));
    }

    #[test]
    fn data_out_sequence_validation_rejects_future_status_data_sequence_and_offset() {
        let mut data_out = IscsiPdu::new(0x05);
        data_out.header_mut()[28..32].copy_from_slice(&5_u32.to_be_bytes());
        data_out.header_mut()[36..40].copy_from_slice(&2_u32.to_be_bytes());
        data_out.header_mut()[40..44].copy_from_slice(&4096_u32.to_be_bytes());

        assert!(super::validate_data_out_sequence(&data_out, 5, 2, 4096).is_ok());

        data_out.header_mut()[28..32].copy_from_slice(&6_u32.to_be_bytes());
        assert!(matches!(
            super::validate_data_out_sequence(&data_out, 5, 2, 4096),
            Err(super::IscsiTcpError::InvalidStatSequence {
                maximum: 5,
                actual: 6,
            })
        ));

        data_out.header_mut()[28..32].copy_from_slice(&5_u32.to_be_bytes());
        data_out.header_mut()[36..40].copy_from_slice(&3_u32.to_be_bytes());
        assert!(matches!(
            super::validate_data_out_sequence(&data_out, 5, 2, 4096),
            Err(super::IscsiTcpError::InvalidDataOutSequence {
                expected: 2,
                actual: 3,
            })
        ));

        data_out.header_mut()[36..40].copy_from_slice(&2_u32.to_be_bytes());
        data_out.header_mut()[40..44].copy_from_slice(&4097_u32.to_be_bytes());
        assert!(matches!(
            super::validate_data_out_sequence(&data_out, 5, 2, 4096),
            Err(super::IscsiTcpError::InvalidDataOutOffset {
                expected: 4096,
                actual: 4097,
            })
        ));
    }

    #[test]
    fn command_sequence_validation_rejects_out_of_order_and_future_ack() {
        let mut request = IscsiPdu::new(0x01);
        request.header_mut()[24..28].copy_from_slice(&7_u32.to_be_bytes());
        let mut expected = 8_u32;
        assert!(matches!(
            super::consume_command_sequence(&request, &mut expected, 1),
            Err(super::IscsiTcpError::InvalidCommandSequence {
                expected: 8,
                actual: 7,
            })
        ));
        assert_eq!(expected, 8);

        request.header_mut()[24..28].copy_from_slice(&8_u32.to_be_bytes());
        request.header_mut()[28..32].copy_from_slice(&2_u32.to_be_bytes());
        assert!(matches!(
            super::consume_command_sequence(&request, &mut expected, 1),
            Err(super::IscsiTcpError::InvalidStatSequence {
                maximum: 1,
                actual: 2,
            })
        ));
        assert_eq!(expected, 8);
    }

    #[test]
    fn command_and_status_sequences_handle_u32_wraparound() {
        let mut request = IscsiPdu::new(0x01);
        request.header_mut()[24..28].copy_from_slice(&u32::MAX.to_be_bytes());
        request.header_mut()[28..32].copy_from_slice(&u32::MAX.to_be_bytes());
        let mut expected = u32::MAX;

        let next = super::consume_command_sequence(&request, &mut expected, 0)
            .expect("accept previous ExpStatSN across wrap");
        assert_eq!(next, 0);
        assert_eq!(expected, 0);

        request.header_mut()[24..28].copy_from_slice(&0_u32.to_be_bytes());
        request.header_mut()[28..32].copy_from_slice(&0_u32.to_be_bytes());
        let next = super::consume_command_sequence(&request, &mut expected, 0)
            .expect("accept wrapped CmdSN and current ExpStatSN");
        assert_eq!(next, 1);
        assert_eq!(expected, 1);
    }

    #[test]
    fn rejects_future_exp_statsn_across_wraparound() {
        let mut request = IscsiPdu::new(0x01);
        request.header_mut()[24..28].copy_from_slice(&5_u32.to_be_bytes());
        request.header_mut()[28..32].copy_from_slice(&0_u32.to_be_bytes());
        let mut expected = 5_u32;

        assert!(matches!(
            super::consume_command_sequence(&request, &mut expected, u32::MAX),
            Err(super::IscsiTcpError::InvalidStatSequence {
                maximum: u32::MAX,
                actual: 0,
            })
        ));
        assert_eq!(expected, 5);
    }

    #[test]
    fn target_factory_receives_initiator_identity_after_login() {
        use std::sync::{Arc, Mutex};

        let files = Files::new();
        let listener = LoopbackIscsiListener::bind(0).expect("bind loopback listener");
        let address = listener.local_addr().expect("listener address");
        let target = files.target();
        let observed = Arc::new(Mutex::new(None));
        let observed_by_server = Arc::clone(&observed);
        let policy = LoginPolicy {
            target_name: "iqn.2026-01.local.rustdisk:target0".to_owned(),
            max_recv_data_segment_length: 256 * 1024,
            allow_unauthenticated_loopback: true,
        };

        let server = thread::spawn(move || {
            listener.serve_next_with_target_factory(policy, move |initiator_name| {
                *observed_by_server.lock().expect("lock observed identity") =
                    Some(initiator_name.to_owned());
                Ok(target)
            })
        });

        let mut client = TcpStream::connect(address).expect("connect to loopback target");
        client
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .expect("read timeout");

        let initiator = "iqn.1991-05.com.example:client42";
        let security = login_request(
            0,
            1,
            &format!(
                "InitiatorName={initiator}\0TargetName=iqn.2026-01.local.rustdisk:target0\0SessionType=Normal\0AuthMethod=None\0HeaderDigest=None\0DataDigest=None\0"
            ),
        );
        client
            .write_all(&security.encode().expect("encode security login"))
            .expect("send login");
        assert_eq!(read_pdu(&mut client).header()[0], 0x23);

        let operational = login_request(
            1,
            3,
            "HeaderDigest=None\0DataDigest=None\0MaxConnections=1\0ErrorRecoveryLevel=0\0",
        );
        client
            .write_all(&operational.encode().expect("encode operational login"))
            .expect("send operational login");
        assert_eq!(read_pdu(&mut client).header()[0], 0x23);

        let mut logout = IscsiPdu::new(0x06);
        logout.header_mut()[16..20].copy_from_slice(&11_u32.to_be_bytes());
        logout.header_mut()[24..28].copy_from_slice(&11_u32.to_be_bytes());
        client
            .write_all(&logout.encode().expect("encode logout"))
            .expect("send logout");
        assert_eq!(read_pdu(&mut client).header()[0], 0x26);

        server
            .join()
            .expect("server thread")
            .expect("serve connection");
        assert_eq!(
            *observed.lock().expect("lock observed identity"),
            Some(initiator.to_owned())
        );
    }

    #[test]
    fn loopback_server_completes_two_r2t_data_out_bursts() {
        let files = Files::with_capacity(1024 * 1024);
        let listener = LoopbackIscsiListener::bind(0).expect("bind loopback listener");
        let address = listener.local_addr().expect("listener address");
        let target = files.target();
        let policy = LoginPolicy {
            target_name: "iqn.2026-01.local.rustdisk:target0".to_owned(),
            max_recv_data_segment_length: 64 * 1024,
            allow_unauthenticated_loopback: true,
        };

        let server = thread::spawn(move || {
            let result = listener.serve_next(target, policy);
            if let Err(error) = &result {
                eprintln!("R2T integration server error: {error:?}");
            }
            result
        });
        let mut client = TcpStream::connect(address).expect("connect to loopback target");
        client
            .set_read_timeout(Some(std::time::Duration::from_secs(10)))
            .expect("read timeout");

        let security = login_request(
            0,
            1,
            "InitiatorName=iqn.1991-05.com.example:r2t-client\0TargetName=iqn.2026-01.local.rustdisk:target0\0SessionType=Normal\0AuthMethod=None\0HeaderDigest=None\0DataDigest=None\0",
        );
        client
            .write_all(&security.encode().expect("encode security login"))
            .expect("send security login");
        assert_eq!(read_pdu(&mut client).header()[0], 0x23);

        let operational = login_request(
            1,
            3,
            "HeaderDigest=None\0DataDigest=None\0MaxConnections=1\0ErrorRecoveryLevel=0\0MaxRecvDataSegmentLength=262144\0FirstBurstLength=32768\0MaxBurstLength=262144\0MaxOutstandingR2T=4\0",
        );
        client
            .write_all(&operational.encode().expect("encode operational login"))
            .expect("send operational login");
        let operational_response = read_pdu(&mut client);
        assert_eq!(operational_response.header()[0], 0x23);
        let negotiated = std::str::from_utf8(operational_response.data_segment())
            .expect("UTF-8 operational response");
        assert!(negotiated.contains("FirstBurstLength=32768\0"));
        assert!(negotiated.contains("MaxBurstLength=262144\0"));
        assert!(negotiated.contains("MaxOutstandingR2T=1\0"));

        let transfer_bytes = 512 * 1024;
        let immediate_bytes = 32 * 1024;
        let mut write_command = IscsiPdu::new(0x01);
        write_command.header_mut()[1] = 0xA0; // Final + write.
        write_command.header_mut()[16..20].copy_from_slice(&11_u32.to_be_bytes());
        write_command.header_mut()[20..24].copy_from_slice(&(transfer_bytes as u32).to_be_bytes());
        write_command.header_mut()[24..28].copy_from_slice(&11_u32.to_be_bytes());
        let mut write_cdb = [0_u8; 16];
        write_cdb[0] = 0x2A;
        write_cdb[7..9].copy_from_slice(&1024_u16.to_be_bytes());
        write_command.header_mut()[32..48].copy_from_slice(&write_cdb);
        write_command.set_data_segment(vec![0xA1; immediate_bytes]);
        client
            .write_all(&write_command.encode().expect("encode WRITE command"))
            .expect("send WRITE command");

        let burst_specs = [
            (0_u32, immediate_bytes as u32, 1_u32, 256 * 1024_usize),
            (
                1,
                (immediate_bytes + 256 * 1024) as u32,
                2,
                transfer_bytes - immediate_bytes - 256 * 1024,
            ),
        ];
        for (r2t_sn, buffer_offset, transfer_tag, desired_length) in burst_specs {
            let r2t = read_pdu(&mut client);
            assert_eq!(r2t.header()[0] & 0x3F, 0x31);
            assert_eq!(
                u32::from_be_bytes(r2t.header()[20..24].try_into().expect("TTT")),
                transfer_tag
            );
            assert_eq!(
                u32::from_be_bytes(r2t.header()[24..28].try_into().expect("R2T StatSN")),
                1,
                "R2T must not advance StatSN"
            );
            assert_eq!(
                u32::from_be_bytes(r2t.header()[36..40].try_into().expect("R2TSN")),
                r2t_sn
            );
            assert_eq!(
                u32::from_be_bytes(r2t.header()[40..44].try_into().expect("BufferOffset")),
                buffer_offset
            );
            assert_eq!(
                u32::from_be_bytes(
                    r2t.header()[44..48]
                        .try_into()
                        .expect("DesiredDataTransferLength")
                ),
                desired_length as u32
            );

            // A zero-length Data-Out PDU is legal and still consumes a DataSN.
            let mut empty_data_out = IscsiPdu::new(0x05);
            empty_data_out.header_mut()[16..20].copy_from_slice(&11_u32.to_be_bytes());
            empty_data_out.header_mut()[20..24].copy_from_slice(&transfer_tag.to_be_bytes());
            empty_data_out.header_mut()[28..32].copy_from_slice(&1_u32.to_be_bytes());
            empty_data_out.header_mut()[36..40].copy_from_slice(&0_u32.to_be_bytes());
            empty_data_out.header_mut()[40..44].copy_from_slice(&buffer_offset.to_be_bytes());
            client
                .write_all(&empty_data_out.encode().expect("encode empty Data-Out"))
                .expect("send empty Data-Out");

            let mut sent = 0_usize;
            let mut data_sn = 1_u32;
            while sent < desired_length {
                let segment_length = (desired_length - sent).min(64 * 1024);
                let final_segment = sent + segment_length == desired_length;
                let mut data_out = IscsiPdu::new(0x05);
                data_out.header_mut()[1] = if final_segment { 0x80 } else { 0x00 };
                data_out.header_mut()[16..20].copy_from_slice(&11_u32.to_be_bytes());
                data_out.header_mut()[20..24].copy_from_slice(&transfer_tag.to_be_bytes());
                data_out.header_mut()[28..32].copy_from_slice(&1_u32.to_be_bytes());
                data_out.header_mut()[36..40].copy_from_slice(&data_sn.to_be_bytes());
                data_out.header_mut()[40..44]
                    .copy_from_slice(&(buffer_offset + sent as u32).to_be_bytes());
                data_out.set_data_segment(vec![0xB7; segment_length]);
                client
                    .write_all(&data_out.encode().expect("encode Data-Out"))
                    .expect("send Data-Out");
                sent += segment_length;
                data_sn = data_sn.wrapping_add(1);
            }
        }

        let write_response = read_pdu(&mut client);
        assert_eq!(write_response.header()[0] & 0x3F, 0x21);
        assert_eq!(write_response.header()[3], 0x00);
        assert_eq!(
            u32::from_be_bytes(
                write_response.header()[24..28]
                    .try_into()
                    .expect("write response StatSN")
            ),
            1
        );

        let mut read_immediate = IscsiPdu::new(0x01);
        read_immediate.header_mut()[1] = 0xC0; // Final + read.
        read_immediate.header_mut()[16..20].copy_from_slice(&12_u32.to_be_bytes());
        read_immediate.header_mut()[20..24].copy_from_slice(&512_u32.to_be_bytes());
        read_immediate.header_mut()[24..28].copy_from_slice(&12_u32.to_be_bytes());
        read_immediate.header_mut()[28..32].copy_from_slice(&2_u32.to_be_bytes());
        let mut first_block_cdb = [0_u8; 16];
        first_block_cdb[0] = 0x28;
        first_block_cdb[8] = 1;
        read_immediate.header_mut()[32..48].copy_from_slice(&first_block_cdb);
        client
            .write_all(&read_immediate.encode().expect("encode immediate-data READ"))
            .expect("send immediate-data READ");
        let immediate_read_response = read_pdu(&mut client);
        assert_eq!(immediate_read_response.header()[0] & 0x3F, 0x25);
        assert_eq!(immediate_read_response.data_segment(), vec![0xA1; 512]);

        let mut read_last = IscsiPdu::new(0x01);
        read_last.header_mut()[1] = 0xC0; // Final + read.
        read_last.header_mut()[16..20].copy_from_slice(&13_u32.to_be_bytes());
        read_last.header_mut()[20..24].copy_from_slice(&512_u32.to_be_bytes());
        read_last.header_mut()[24..28].copy_from_slice(&13_u32.to_be_bytes());
        read_last.header_mut()[28..32].copy_from_slice(&3_u32.to_be_bytes());
        let mut last_block_cdb = [0_u8; 16];
        last_block_cdb[0] = 0x28;
        last_block_cdb[2..6].copy_from_slice(&1023_u32.to_be_bytes());
        last_block_cdb[8] = 1;
        read_last.header_mut()[32..48].copy_from_slice(&last_block_cdb);
        client
            .write_all(&read_last.encode().expect("encode R2T-data READ"))
            .expect("send R2T-data READ");
        let last_read_response = read_pdu(&mut client);
        assert_eq!(last_read_response.header()[0] & 0x3F, 0x25);
        assert_eq!(last_read_response.data_segment(), vec![0xB7; 512]);

        let mut logout = IscsiPdu::new(0x06);
        logout.header_mut()[16..20].copy_from_slice(&14_u32.to_be_bytes());
        logout.header_mut()[24..28].copy_from_slice(&14_u32.to_be_bytes());
        logout.header_mut()[28..32].copy_from_slice(&4_u32.to_be_bytes());
        client
            .write_all(&logout.encode().expect("encode logout"))
            .expect("send logout");
        assert_eq!(read_pdu(&mut client).header()[0] & 0x3F, 0x26);

        server
            .join()
            .expect("server thread")
            .expect("serve connection");
    }

    #[test]
    fn loopback_server_completes_chap_authentication_before_scsi_access() {
        let files = Files::new();
        let listener = LoopbackIscsiListener::bind(0).expect("bind loopback listener");
        let address = listener.local_addr().expect("listener address");
        let target = files.target();
        let initiator_name = "iqn.1991-05.com.example:chap-client";
        let target_name = "iqn.2026-01.local.rustdisk:target0";
        let initiator_secret =
            ChapSecret::from_bytes(b"initiator-secret").expect("16-byte CHAP secret");
        let mut credentials = ChapCredentialStore::new();
        credentials
            .insert(initiator_name, initiator_secret.clone())
            .expect("provision initiator credential");
        let authentication =
            ChapAuthConfig::new(credentials, target_name, None, false).expect("CHAP config");
        let policy = LoginPolicy {
            target_name: target_name.to_owned(),
            max_recv_data_segment_length: 256 * 1024,
            allow_unauthenticated_loopback: false,
        };

        let server = thread::spawn(move || {
            listener
                .serve_next_with_chap_target_factory(policy, authentication, move |_| Ok(target))
        });
        let mut client = TcpStream::connect(address).expect("connect to loopback target");
        client
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .expect("read timeout");

        let security = login_request(
            0,
            1,
            "InitiatorName=iqn.1991-05.com.example:chap-client\0TargetName=iqn.2026-01.local.rustdisk:target0\0SessionType=Normal\0AuthMethod=CHAP\0",
        );
        client
            .write_all(&security.encode().expect("encode CHAP method login"))
            .expect("send CHAP method login");
        let method_response = read_pdu(&mut client);
        assert_eq!(method_response.header()[0], 0x23);
        assert_eq!(method_response.header()[1] & 0x80, 0);
        let method_text =
            std::str::from_utf8(method_response.data_segment()).expect("UTF-8 CHAP method");
        assert!(method_text.contains("AuthMethod=CHAP\0"));

        let mut algorithm = IscsiPdu::new(0x03);
        algorithm.header_mut()[1] = 0; // Security stage, no transition.
        algorithm.header_mut()[8..14].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
        algorithm.header_mut()[16..20].copy_from_slice(&9_u32.to_be_bytes());
        algorithm.header_mut()[24..28].copy_from_slice(&10_u32.to_be_bytes());
        algorithm.set_data_segment(b"CHAP_A=5\0".to_vec());
        client
            .write_all(&algorithm.encode().expect("encode CHAP algorithm"))
            .expect("send CHAP algorithm");
        let challenge_response = read_pdu(&mut client);
        assert_eq!(challenge_response.header()[1] & 0x80, 0);
        let challenge_text =
            std::str::from_utf8(challenge_response.data_segment()).expect("UTF-8 CHAP challenge");
        let parameters = challenge_text
            .split_terminator('\0')
            .map(|entry| entry.split_once('=').expect("CHAP key/value"))
            .collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(parameters.get("CHAP_A"), Some(&"5"));
        let identifier = parameters
            .get("CHAP_I")
            .expect("CHAP identifier")
            .parse::<u8>()
            .expect("decimal identifier");
        let challenge = decode_binary_value(parameters.get("CHAP_C").expect("CHAP challenge"), 16)
            .expect("binary challenge");
        let challenge: [u8; 16] = challenge.try_into().expect("16-byte challenge");
        let response = chap_md5_response(identifier, &initiator_secret, &challenge);
        let response_text = format!(
            "CHAP_N={initiator_name}\0CHAP_R={}\0",
            encode_binary_value(&response)
        );
        let authenticated = login_request(0, 1, &response_text);
        client
            .write_all(&authenticated.encode().expect("encode CHAP response"))
            .expect("send CHAP response");
        let authenticated_response = read_pdu(&mut client);
        assert_eq!(authenticated_response.header()[0], 0x23);
        assert_ne!(authenticated_response.header()[1] & 0x80, 0);

        let operational = login_request(
            1,
            3,
            "HeaderDigest=None\0DataDigest=None\0MaxConnections=1\0ErrorRecoveryLevel=0\0",
        );
        client
            .write_all(&operational.encode().expect("encode operational login"))
            .expect("send operational login");
        let operational_response = read_pdu(&mut client);
        assert_eq!(operational_response.header()[0], 0x23);
        assert_ne!(operational_response.header()[1] & 0x80, 0);
        assert_eq!(
            u16::from_be_bytes([
                operational_response.header()[14],
                operational_response.header()[15]
            ]),
            1
        );

        let mut command = IscsiPdu::new(0x01);
        command.header_mut()[1] = 0xC0; // Final + read.
        command.header_mut()[16..20].copy_from_slice(&11_u32.to_be_bytes());
        command.header_mut()[20..24].copy_from_slice(&36_u32.to_be_bytes());
        command.header_mut()[24..28].copy_from_slice(&11_u32.to_be_bytes());
        command.header_mut()[28..32].copy_from_slice(&1_u32.to_be_bytes());
        let mut cdb = [0_u8; 16];
        cdb[0] = 0x12;
        cdb[4] = 36;
        command.header_mut()[32..48].copy_from_slice(&cdb);
        client
            .write_all(&command.encode().expect("encode post-CHAP SCSI inquiry"))
            .expect("send post-CHAP SCSI inquiry");
        let inquiry = read_pdu(&mut client);
        assert_eq!(inquiry.header()[0], 0x25);
        assert_eq!(&inquiry.data_segment()[8..16], b"RUSTDISK");

        drop(client);
        server
            .join()
            .expect("CHAP server thread")
            .expect("serve CHAP connection");
    }

    #[test]
    fn loopback_server_completes_login_and_scsi_inquiry() {
        let files = Files::new();
        let listener = LoopbackIscsiListener::bind(0).expect("bind loopback listener");
        let address = listener.local_addr().expect("listener address");
        let target = files.target();
        let policy = LoginPolicy {
            target_name: "iqn.2026-01.local.rustdisk:target0".to_owned(),
            max_recv_data_segment_length: 256 * 1024,
            allow_unauthenticated_loopback: true,
        };

        let server = thread::spawn(move || listener.serve_next(target, policy));
        let mut client = TcpStream::connect(address).expect("connect to loopback target");
        client
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .expect("read timeout");

        let security = login_request(
            0,
            1,
            "InitiatorName=iqn.1991-05.com.example:client0\0TargetName=iqn.2026-01.local.rustdisk:target0\0SessionType=Normal\0AuthMethod=None\0HeaderDigest=None\0DataDigest=None\0",
        );
        client
            .write_all(&security.encode().expect("encode security login"))
            .expect("send login");
        assert_eq!(read_pdu(&mut client).header()[0], 0x23);

        let operational = login_request(
            1,
            3,
            "HeaderDigest=None\0DataDigest=None\0MaxConnections=1\0ErrorRecoveryLevel=0\0MaxRecvDataSegmentLength=512\0",
        );
        client
            .write_all(&operational.encode().expect("encode operational login"))
            .expect("send operational");
        let response = read_pdu(&mut client);
        assert_eq!(response.header()[0], 0x23);
        assert_eq!(
            u16::from_be_bytes([response.header()[14], response.header()[15]]),
            1
        );

        let mut command = IscsiPdu::new(0x01);
        command.header_mut()[1] = 0xC0; // Final + read.
        command.header_mut()[16..20].copy_from_slice(&11_u32.to_be_bytes());
        command.header_mut()[20..24].copy_from_slice(&36_u32.to_be_bytes());
        command.header_mut()[24..28].copy_from_slice(&11_u32.to_be_bytes());
        let mut cdb = [0_u8; 16];
        cdb[0] = 0x12;
        cdb[4] = 36;
        command.header_mut()[32..48].copy_from_slice(&cdb);
        client
            .write_all(&command.encode().expect("encode SCSI command"))
            .expect("send SCSI command");

        let data_in = read_pdu(&mut client);
        assert_eq!(data_in.header()[0], 0x25);
        assert_eq!(data_in.header()[1] & 0x81, 0x81);
        assert_eq!(&data_in.data_segment()[8..16], b"RUSTDISK");

        let mut multi_segment_read = IscsiPdu::new(0x01);
        multi_segment_read.header_mut()[1] = 0xC0; // Final + read.
        multi_segment_read.header_mut()[16..20].copy_from_slice(&12_u32.to_be_bytes());
        multi_segment_read.header_mut()[20..24].copy_from_slice(&4096_u32.to_be_bytes());
        multi_segment_read.header_mut()[24..28].copy_from_slice(&12_u32.to_be_bytes());
        let mut multi_segment_cdb = [0_u8; 16];
        multi_segment_cdb[0] = 0x28;
        multi_segment_cdb[8] = 8;
        multi_segment_read.header_mut()[32..48].copy_from_slice(&multi_segment_cdb);
        client
            .write_all(
                &multi_segment_read
                    .encode()
                    .expect("encode multi-segment read"),
            )
            .expect("send multi-segment read");
        let segments = read_pdus(&mut client, 8);
        for (data_sn, segment) in segments.iter().enumerate() {
            assert_eq!(segment.header()[0], 0x25);
            assert_eq!(segment.data_segment().len(), 512);
            assert_eq!(
                u32::from_be_bytes(segment.header()[36..40].try_into().expect("DataSN")),
                data_sn as u32
            );
            assert_eq!(segment.header()[1] & 0x80 != 0, data_sn == 7);
        }

        let mut write_command = IscsiPdu::new(0x01);
        write_command.header_mut()[1] = 0xA0; // Final + write.
        write_command.header_mut()[16..20].copy_from_slice(&12_u32.to_be_bytes());
        write_command.header_mut()[20..24].copy_from_slice(&512_u32.to_be_bytes());
        write_command.header_mut()[24..28].copy_from_slice(&13_u32.to_be_bytes());
        let mut write_cdb = [0_u8; 16];
        write_cdb[0] = 0x2A;
        write_cdb[5] = 2;
        write_cdb[8] = 1;
        write_command.header_mut()[32..48].copy_from_slice(&write_cdb);
        write_command.set_data_segment(vec![0xA5; 512]);
        client
            .write_all(&write_command.encode().expect("encode WRITE command"))
            .expect("send WRITE command");
        let write_response = read_pdu(&mut client);
        assert_eq!(write_response.header()[0], 0x21);
        assert_eq!(write_response.header()[3], 0x00);

        let mut read_command = IscsiPdu::new(0x01);
        read_command.header_mut()[1] = 0xC0; // Final + read.
        read_command.header_mut()[16..20].copy_from_slice(&13_u32.to_be_bytes());
        read_command.header_mut()[20..24].copy_from_slice(&512_u32.to_be_bytes());
        read_command.header_mut()[24..28].copy_from_slice(&14_u32.to_be_bytes());
        let mut read_cdb = [0_u8; 16];
        read_cdb[0] = 0x28;
        read_cdb[5] = 2;
        read_cdb[8] = 1;
        read_command.header_mut()[32..48].copy_from_slice(&read_cdb);
        client
            .write_all(&read_command.encode().expect("encode READ command"))
            .expect("send READ command");
        let read_response = read_pdu(&mut client);
        assert_eq!(read_response.header()[0], 0x25);
        assert_eq!(read_response.data_segment(), vec![0xA5; 512]);

        let mut logout = IscsiPdu::new(0x06);
        logout.header_mut()[16..20].copy_from_slice(&14_u32.to_be_bytes());
        logout.header_mut()[24..28].copy_from_slice(&15_u32.to_be_bytes());
        client
            .write_all(&logout.encode().expect("encode logout"))
            .expect("send logout");
        assert_eq!(read_pdu(&mut client).header()[0], 0x26);

        server
            .join()
            .expect("server thread")
            .expect("serve connection");
    }
}
