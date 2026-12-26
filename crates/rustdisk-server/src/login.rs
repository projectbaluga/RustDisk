//! Restricted iSCSI login negotiation for the initial loopback prototype.
//!
//! Only unauthenticated login with digest negotiation disabled is supported.
//! The TCP wrapper enforces loopback peer addresses and binds to 127.0.0.1;
//! this login mode must never be exposed to an untrusted or shared network.

use std::collections::BTreeMap;

use crate::chap::{
    CHAP_MD5_ALGORITHM, CHAP_RESPONSE_BYTES, ChapAuthConfig, ChapChallenge, ChapError,
    chap_md5_response, decode_binary_value, encode_binary_value, verify_chap_response,
};
use crate::iscsi::IscsiPdu;

const TARGET_FIRST_BURST_LENGTH: u32 = 64 * 1024;
const TARGET_MAX_BURST_LENGTH: u32 = 256 * 1024;
const TARGET_MAX_OUTSTANDING_R2T: u32 = 1;

/// iSCSI login negotiation stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginStage {
    /// Security negotiation.
    Security,
    /// Operational parameter negotiation.
    Operational,
    /// Full feature phase.
    FullFeature,
}

impl LoginStage {
    const fn code(self) -> u8 {
        match self {
            Self::Security => 0,
            Self::Operational => 1,
            Self::FullFeature => 3,
        }
    }

    const fn next(self) -> Option<Self> {
        match self {
            Self::Security => Some(Self::Operational),
            Self::Operational => Some(Self::FullFeature),
            Self::FullFeature => None,
        }
    }
}

/// Policy for the restricted login negotiator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginPolicy {
    /// Exact target IQN accepted by this login session.
    pub target_name: String,
    /// Maximum data segment the target advertises as receive capacity.
    pub max_recv_data_segment_length: u32,
    /// Must be true only when the caller restricts access to loopback.
    pub allow_unauthenticated_loopback: bool,
}

/// Login negotiation failures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginError {
    /// PDU is not an iSCSI Login Request.
    NotLoginRequest,
    /// Login request uses an unsupported protocol version.
    UnsupportedVersion,
    /// Login request stage does not match the session stage.
    UnexpectedStage,
    /// Login requested an unsupported stage transition.
    InvalidTransition,
    /// Text segment is malformed or not UTF-8.
    MalformedText,
    /// A text key appears more than once.
    DuplicateKey(String),
    /// Required key is absent.
    MissingKey(&'static str),
    /// Initiator supplied a target name that does not match this target.
    TargetNameMismatch,
    /// Only normal sessions are supported.
    UnsupportedSessionType,
    /// Unauthenticated login is disabled by policy.
    AuthenticationRequired,
    /// The initiator did not offer the None authentication method.
    UnsupportedAuthentication,
    /// Digest negotiation must resolve to None.
    UnsupportedDigest,
    /// A negotiated integer parameter is invalid.
    InvalidParameter(&'static str),
    /// CHAP authentication failed without exposing the specific credential failure.
    ChapAuthenticationFailed,
    /// The OS cryptographic random source failed during CHAP.
    ChapEntropyUnavailable,
    /// CmdSN cannot be incremented safely.
    SequenceOverflow,
}

#[derive(Debug, Clone)]
enum ChapPhase {
    AwaitMethod,
    AwaitAlgorithm,
    AwaitResponse(ChapChallenge),
    Authenticated,
}

#[derive(Debug, Clone)]
enum LoginAuthentication {
    UnauthenticatedLoopback,
    Chap {
        config: ChapAuthConfig,
        phase: ChapPhase,
    },
}

/// Restricted iSCSI login state for one connection.
pub struct LoginSession {
    policy: LoginPolicy,
    authentication: LoginAuthentication,
    stage: LoginStage,
    initiator_name: Option<String>,
    isid: Option<[u8; 6]>,
    tsih: u16,
    next_cmd_sn: u32,
    initiator_max_recv_data_segment_length: u32,
    first_burst_length: u32,
    max_burst_length: u32,
    max_outstanding_r2t: u32,
    immediate_data: bool,
}

impl LoginSession {
    /// Creates a new login session. Unauthenticated mode is rejected unless
    /// the caller explicitly marks the listener as loopback-only.
    pub fn new(policy: LoginPolicy) -> Result<Self, LoginError> {
        if !policy.allow_unauthenticated_loopback {
            return Err(LoginError::AuthenticationRequired);
        }
        Self::build(policy, LoginAuthentication::UnauthenticatedLoopback)
    }

    /// Creates a CHAP-authenticated login session.
    ///
    /// CHAP login is independent of the unauthenticated-loopback opt-in. The
    /// current TCP listener still enforces loopback-only peer addresses until
    /// network ACLs and the complete service security boundary are implemented.
    pub fn new_with_chap(
        policy: LoginPolicy,
        config: ChapAuthConfig,
    ) -> Result<Self, LoginError> {
        if config.target_name() != policy.target_name {
            return Err(LoginError::TargetNameMismatch);
        }
        Self::build(
            policy,
            LoginAuthentication::Chap {
                config,
                phase: ChapPhase::AwaitMethod,
            },
        )
    }

    fn build(
        policy: LoginPolicy,
        authentication: LoginAuthentication,
    ) -> Result<Self, LoginError> {
        if policy.target_name.is_empty() {
            return Err(LoginError::MissingKey("TargetName"));
        }
        if !(512..=0x00FF_FFFF).contains(&policy.max_recv_data_segment_length) {
            return Err(LoginError::InvalidParameter("MaxRecvDataSegmentLength"));
        }
        Ok(Self {
            policy,
            authentication,
            stage: LoginStage::Security,
            initiator_name: None,
            isid: None,
            tsih: 0,
            next_cmd_sn: 0,
            initiator_max_recv_data_segment_length: 8192,
            first_burst_length: TARGET_FIRST_BURST_LENGTH,
            max_burst_length: TARGET_MAX_BURST_LENGTH,
            max_outstanding_r2t: TARGET_MAX_OUTSTANDING_R2T,
            immediate_data: true,
        })
    }

    /// Returns the current login stage.
    #[must_use]
    pub const fn stage(&self) -> LoginStage {
        self.stage
    }

    /// Returns the initiator name after successful security negotiation.
    #[must_use]
    pub fn initiator_name(&self) -> Option<&str> {
        self.initiator_name.as_deref()
    }

    /// Returns true after transition to the full feature phase.
    #[must_use]
    pub const fn is_full_feature(&self) -> bool {
        matches!(self.stage, LoginStage::FullFeature)
    }

    /// Returns the next CmdSN expected after login negotiation.
    #[must_use]
    pub const fn next_cmd_sn(&self) -> u32 {
        self.next_cmd_sn
    }

    /// Returns the maximum Data-In segment length accepted by the initiator.
    #[must_use]
    pub const fn initiator_max_recv_data_segment_length(&self) -> u32 {
        self.initiator_max_recv_data_segment_length
    }

    /// Returns the negotiated FirstBurstLength.
    #[must_use]
    pub const fn first_burst_length(&self) -> u32 {
        self.first_burst_length
    }

    /// Returns the negotiated MaxBurstLength.
    #[must_use]
    pub const fn max_burst_length(&self) -> u32 {
        self.max_burst_length
    }

    /// Returns the negotiated MaxOutstandingR2T.
    #[must_use]
    pub const fn max_outstanding_r2t(&self) -> u32 {
        self.max_outstanding_r2t
    }

    /// Returns whether immediate data was enabled by negotiation.
    #[must_use]
    pub const fn immediate_data_enabled(&self) -> bool {
        self.immediate_data
    }

    /// Processes one Login Request and returns a Login Response.
    pub fn handle_login_request(&mut self, request: &IscsiPdu) -> Result<IscsiPdu, LoginError> {
        if request.header()[0] & 0x3F != 0x03 {
            return Err(LoginError::NotLoginRequest);
        }
        if request.header()[2] != 0 || request.header()[3] != 0 {
            return Err(LoginError::UnsupportedVersion);
        }

        let flags = request.header()[1];
        let current_stage = (flags >> 2) & 0x03;
        let next_stage = flags & 0x03;
        let transit = flags & 0x80 != 0;
        if current_stage != self.stage.code() {
            return Err(LoginError::UnexpectedStage);
        }
        if transit && self.stage.next().map(LoginStage::code) != Some(next_stage) {
            return Err(LoginError::InvalidTransition);
        }

        let cmd_sn = u32::from_be_bytes(
            request.header()[24..28]
                .try_into()
                .map_err(|_| LoginError::SequenceOverflow)?,
        );
        // CmdSN is a 32-bit serial number and wraps from MAX to zero.
        let next_cmd_sn = cmd_sn.wrapping_add(1);

        let parameters = parse_text_segment(request.data_segment())?;
        let (response_parameters, response_transit) = match self.stage {
            LoginStage::Security => self.negotiate_security(&parameters, request, transit)?,
            LoginStage::Operational => (self.negotiate_operational(&parameters)?, transit),
            LoginStage::FullFeature => return Err(LoginError::UnexpectedStage),
        };

        if response_transit {
            self.stage = self.stage.next().ok_or(LoginError::InvalidTransition)?;
            if self.stage == LoginStage::FullFeature {
                self.tsih = 1;
            }
        }
        self.next_cmd_sn = next_cmd_sn;
        let mut response = IscsiPdu::new(0x23); // Login Response.
        let response_stage = if response_transit {
            next_stage
        } else {
            current_stage
        };
        response.header_mut()[1] =
            (u8::from(response_transit) << 7) | (current_stage << 2) | response_stage;
        response.header_mut()[2] = 0;
        response.header_mut()[3] = 0;
        if let Some(isid) = self.isid {
            response.header_mut()[8..14].copy_from_slice(&isid);
        }
        response.header_mut()[14..16].copy_from_slice(&self.tsih.to_be_bytes());
        response.header_mut()[16..20].copy_from_slice(&request.header()[16..20]);
        response.header_mut()[24..28].copy_from_slice(&0_u32.to_be_bytes());
        response.header_mut()[28..32].copy_from_slice(&next_cmd_sn.to_be_bytes());
        response.header_mut()[32..36].copy_from_slice(&next_cmd_sn.to_be_bytes());
        response.set_data_segment(encode_text_segment(&response_parameters));
        Ok(response)
    }

    fn negotiate_security(
        &mut self,
        parameters: &BTreeMap<String, String>,
        request: &IscsiPdu,
        transit: bool,
    ) -> Result<(BTreeMap<String, String>, bool), LoginError> {
        match &mut self.authentication {
            LoginAuthentication::UnauthenticatedLoopback => {
                let initiator_name = required(parameters, "InitiatorName")?;
                if required(parameters, "TargetName")? != self.policy.target_name {
                    return Err(LoginError::TargetNameMismatch);
                }
                if parameters.get("SessionType").map(String::as_str) != Some("Normal") {
                    return Err(LoginError::UnsupportedSessionType);
                }
                if !offers(parameters.get("AuthMethod"), "None") {
                    return Err(LoginError::UnsupportedAuthentication);
                }
                validate_none_digest(parameters, "HeaderDigest")?;
                validate_none_digest(parameters, "DataDigest")?;

                let mut isid = [0_u8; 6];
                isid.copy_from_slice(&request.header()[8..14]);
                self.isid = Some(isid);
                self.initiator_name = Some(initiator_name.to_owned());

                let mut response = BTreeMap::new();
                response.insert("AuthMethod".to_owned(), "None".to_owned());
                response.insert("HeaderDigest".to_owned(), "None".to_owned());
                response.insert("DataDigest".to_owned(), "None".to_owned());
                Ok((response, transit))
            }
            LoginAuthentication::Chap { config, phase } => match phase {
                ChapPhase::AwaitMethod => {
                    let initiator_name = required(parameters, "InitiatorName")?;
                    if required(parameters, "TargetName")? != self.policy.target_name {
                        return Err(LoginError::TargetNameMismatch);
                    }
                    if parameters.get("SessionType").map(String::as_str) != Some("Normal") {
                        return Err(LoginError::UnsupportedSessionType);
                    }
                    if !offers(parameters.get("AuthMethod"), "CHAP") {
                        return Err(LoginError::UnsupportedAuthentication);
                    }

                    let mut isid = [0_u8; 6];
                    isid.copy_from_slice(&request.header()[8..14]);
                    self.isid = Some(isid);
                    self.initiator_name = Some(initiator_name.to_owned());
                    *phase = ChapPhase::AwaitAlgorithm;

                    let mut response = BTreeMap::new();
                    response.insert("AuthMethod".to_owned(), "CHAP".to_owned());
                    // Authentication method selection is a response, not the
                    // end of the Security Negotiation stage.
                    Ok((response, false))
                }
                ChapPhase::AwaitAlgorithm => {
                    let algorithms = required(parameters, "CHAP_A")?;
                    if !algorithms
                        .split(',')
                        .any(|candidate| candidate.trim() == CHAP_MD5_ALGORITHM.to_string())
                    {
                        return Err(LoginError::UnsupportedAuthentication);
                    }
                    let challenge = ChapChallenge::generate().map_err(|error| match error {
                        ChapError::EntropyUnavailable => LoginError::ChapEntropyUnavailable,
                        _ => LoginError::ChapAuthenticationFailed,
                    })?;
                    let mut response = BTreeMap::new();
                    response.insert("CHAP_A".to_owned(), CHAP_MD5_ALGORITHM.to_string());
                    response.insert("CHAP_I".to_owned(), challenge.identifier().to_string());
                    response.insert("CHAP_C".to_owned(), challenge.encoded_value());
                    *phase = ChapPhase::AwaitResponse(challenge);
                    Ok((response, false))
                }
                ChapPhase::AwaitResponse(challenge) => {
                    let initiator_name = self
                        .initiator_name
                        .as_deref()
                        .ok_or(LoginError::ChapAuthenticationFailed)?;
                    let chap_name = required(parameters, "CHAP_N")?;
                    // This implementation deliberately binds CHAP_N to the
                    // configured InitiatorName. Separate authentication
                    // aliases can be added only with an explicit mapping.
                    if chap_name != initiator_name {
                        return Err(LoginError::ChapAuthenticationFailed);
                    }
                    let received_response = decode_binary_value(
                        required(parameters, "CHAP_R")?,
                        CHAP_RESPONSE_BYTES,
                    )
                    .map_err(|_| LoginError::ChapAuthenticationFailed)?;
                    let received_response: [u8; CHAP_RESPONSE_BYTES] = received_response
                        .try_into()
                        .map_err(|_| LoginError::ChapAuthenticationFailed)?;
                    let secret = config
                        .initiator_secret(chap_name)
                        .map_err(|_| LoginError::ChapAuthenticationFailed)?;
                    if !verify_chap_response(
                        challenge.identifier(),
                        secret,
                        challenge.value(),
                        &received_response,
                    ) {
                        return Err(LoginError::ChapAuthenticationFailed);
                    }

                    let has_mutual_identifier = parameters.contains_key("CHAP_I");
                    let has_mutual_challenge = parameters.contains_key("CHAP_C");
                    if has_mutual_identifier != has_mutual_challenge
                        || (config.require_mutual_authentication() && !has_mutual_identifier)
                    {
                        return Err(LoginError::ChapAuthenticationFailed);
                    }

                    let mut response = BTreeMap::new();
                    if has_mutual_identifier {
                        let target_secret = config
                            .target_secret()
                            .ok_or(LoginError::ChapAuthenticationFailed)?;
                        let target_identifier = required(parameters, "CHAP_I")?
                            .parse::<u8>()
                            .map_err(|_| LoginError::ChapAuthenticationFailed)?;
                        let target_challenge = decode_binary_value(
                            required(parameters, "CHAP_C")?,
                            CHAP_RESPONSE_BYTES,
                        )
                        .map_err(|_| LoginError::ChapAuthenticationFailed)?;
                        let target_challenge: [u8; CHAP_RESPONSE_BYTES] = target_challenge
                            .try_into()
                            .map_err(|_| LoginError::ChapAuthenticationFailed)?;
                        let target_response = chap_md5_response(
                            target_identifier,
                            target_secret,
                            &target_challenge,
                        );
                        response.insert("CHAP_N".to_owned(), config.target_name().to_owned());
                        response.insert("CHAP_R".to_owned(), encode_binary_value(&target_response));
                    }
                    *phase = ChapPhase::Authenticated;
                    Ok((response, transit))
                }
                ChapPhase::Authenticated => {
                    if !parameters.is_empty() {
                        return Err(LoginError::ChapAuthenticationFailed);
                    }
                    Ok((BTreeMap::new(), transit))
                }
            },
        }
    }

    fn negotiate_operational(
        &mut self,
        parameters: &BTreeMap<String, String>,
    ) -> Result<BTreeMap<String, String>, LoginError> {
        validate_none_digest(parameters, "HeaderDigest")?;
        validate_none_digest(parameters, "DataDigest")?;
        validate_numeric_parameter(parameters, "MaxConnections", 1)?;
        validate_numeric_parameter(parameters, "ErrorRecoveryLevel", 0)?;

        // InitialR2T uses the Boolean OR rule. RustDisk requires it to be Yes,
        // so an initiator's No offer still negotiates to Yes.
        let _initiator_initial_r2t = boolean_parameter(parameters, "InitialR2T", false)?;
        // ImmediateData uses the Boolean AND rule; RustDisk supports Yes.
        let immediate_data = boolean_parameter(parameters, "ImmediateData", true)?;

        let initiator_max_recv = numeric_parameter(
            parameters,
            "MaxRecvDataSegmentLength",
            8192,
            512,
            0x00FF_FFFF,
        )?;
        let first_burst_length = numeric_parameter(
            parameters,
            "FirstBurstLength",
            TARGET_FIRST_BURST_LENGTH,
            512,
            0x00FF_FFFF,
        )?
        .min(TARGET_FIRST_BURST_LENGTH);
        let max_burst_length = numeric_parameter(
            parameters,
            "MaxBurstLength",
            TARGET_MAX_BURST_LENGTH,
            512,
            0x00FF_FFFF,
        )?
        .min(TARGET_MAX_BURST_LENGTH);
        let max_outstanding_r2t = numeric_parameter(
            parameters,
            "MaxOutstandingR2T",
            TARGET_MAX_OUTSTANDING_R2T,
            1,
            u16::MAX as u32,
        )?
        .min(TARGET_MAX_OUTSTANDING_R2T);

        self.initiator_max_recv_data_segment_length = initiator_max_recv;
        self.first_burst_length = first_burst_length;
        self.max_burst_length = max_burst_length;
        self.max_outstanding_r2t = max_outstanding_r2t;
        self.immediate_data = immediate_data;

        let mut response = BTreeMap::new();
        response.insert("HeaderDigest".to_owned(), "None".to_owned());
        response.insert("DataDigest".to_owned(), "None".to_owned());
        response.insert("MaxConnections".to_owned(), "1".to_owned());
        response.insert("InitialR2T".to_owned(), "Yes".to_owned());
        response.insert(
            "ImmediateData".to_owned(),
            if immediate_data { "Yes" } else { "No" }.to_owned(),
        );
        response.insert(
            "MaxRecvDataSegmentLength".to_owned(),
            self.policy.max_recv_data_segment_length.to_string(),
        );
        response.insert(
            "FirstBurstLength".to_owned(),
            first_burst_length.to_string(),
        );
        response.insert("MaxBurstLength".to_owned(), max_burst_length.to_string());
        response.insert(
            "MaxOutstandingR2T".to_owned(),
            max_outstanding_r2t.to_string(),
        );
        response.insert("ErrorRecoveryLevel".to_owned(), "0".to_owned());
        Ok(response)
    }
}

fn required<'a>(
    parameters: &'a BTreeMap<String, String>,
    key: &'static str,
) -> Result<&'a str, LoginError> {
    parameters
        .get(key)
        .map(String::as_str)
        .filter(|value| !value.is_empty())
        .ok_or(LoginError::MissingKey(key))
}

fn offers(value: Option<&String>, option: &str) -> bool {
    value.is_some_and(|value| value.split(',').any(|candidate| candidate.trim() == option))
}

fn validate_none_digest(
    parameters: &BTreeMap<String, String>,
    key: &'static str,
) -> Result<(), LoginError> {
    if parameters
        .get(key)
        .is_some_and(|value| !offers(Some(value), "None"))
    {
        return Err(LoginError::UnsupportedDigest);
    }
    Ok(())
}

fn boolean_parameter(
    parameters: &BTreeMap<String, String>,
    key: &'static str,
    default: bool,
) -> Result<bool, LoginError> {
    match parameters.get(key).map(String::as_str) {
        Some(value) if value.eq_ignore_ascii_case("Yes") => Ok(true),
        Some(value) if value.eq_ignore_ascii_case("No") => Ok(false),
        Some(_) => Err(LoginError::InvalidParameter(key)),
        None => Ok(default),
    }
}

fn numeric_parameter(
    parameters: &BTreeMap<String, String>,
    key: &'static str,
    default: u32,
    minimum: u32,
    maximum: u32,
) -> Result<u32, LoginError> {
    let value = parameters
        .get(key)
        .map(|value| value.parse::<u32>())
        .transpose()
        .map_err(|_| LoginError::InvalidParameter(key))?
        .unwrap_or(default);
    if !(minimum..=maximum).contains(&value) {
        return Err(LoginError::InvalidParameter(key));
    }
    Ok(value)
}

fn validate_numeric_parameter(
    parameters: &BTreeMap<String, String>,
    key: &'static str,
    supported: u32,
) -> Result<(), LoginError> {
    if let Some(value) = parameters.get(key) {
        let parsed = value
            .parse::<u32>()
            .map_err(|_| LoginError::InvalidParameter(key))?;
        if parsed != supported {
            return Err(LoginError::InvalidParameter(key));
        }
    }
    Ok(())
}

fn parse_text_segment(data: &[u8]) -> Result<BTreeMap<String, String>, LoginError> {
    if !data.is_empty() && data.last() != Some(&0) {
        return Err(LoginError::MalformedText);
    }
    let mut parameters = BTreeMap::new();
    for entry in data
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
    {
        let entry = std::str::from_utf8(entry).map_err(|_| LoginError::MalformedText)?;
        let (key, value) = entry.split_once('=').ok_or(LoginError::MalformedText)?;
        if key.is_empty()
            || parameters
                .insert(key.to_owned(), value.to_owned())
                .is_some()
        {
            return Err(LoginError::DuplicateKey(key.to_owned()));
        }
    }
    Ok(parameters)
}

fn encode_text_segment(parameters: &BTreeMap<String, String>) -> Vec<u8> {
    let mut data = Vec::new();
    for (key, value) in parameters {
        data.extend_from_slice(key.as_bytes());
        data.push(b'=');
        data.extend_from_slice(value.as_bytes());
        data.push(0);
    }
    data
}

#[cfg(test)]
mod tests {
    use super::{LoginError, LoginPolicy, LoginSession, LoginStage};
    use crate::chap::{
        ChapAuthConfig, ChapCredentialStore, ChapError, ChapSecret, chap_md5_response,
        decode_binary_value, encode_binary_value, verify_chap_response,
    };
    use crate::iscsi::IscsiPdu;
    use std::collections::BTreeMap;

    fn session() -> LoginSession {
        LoginSession::new(LoginPolicy {
            target_name: "iqn.2026-01.local.rustdisk:target0".to_owned(),
            max_recv_data_segment_length: 262_144,
            allow_unauthenticated_loopback: true,
        })
        .expect("create login session")
    }

    fn request(stage: u8, next_stage: u8, transit: bool, text: &str) -> IscsiPdu {
        let mut pdu = IscsiPdu::new(0x03);
        pdu.header_mut()[1] = (u8::from(transit) << 7) | (stage << 2) | next_stage;
        pdu.header_mut()[8..14].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
        pdu.header_mut()[16..20].copy_from_slice(&7_u32.to_be_bytes());
        pdu.header_mut()[24..28].copy_from_slice(&9_u32.to_be_bytes());
        pdu.set_data_segment(text.as_bytes().to_vec());
        pdu
    }

    fn security_text(target_name: &str, auth: &str) -> String {
        format!(
            "InitiatorName=iqn.1991-05.com.example:client0\0TargetName={target_name}\0SessionType=Normal\0AuthMethod={auth}\0HeaderDigest=None\0DataDigest=None\0"
        )
    }

    fn response_parameters(pdu: &IscsiPdu) -> BTreeMap<String, String> {
        let mut result = BTreeMap::new();
        for entry in pdu
            .data_segment()
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty())
        {
            let text = std::str::from_utf8(entry).expect("UTF-8 response");
            let (key, value) = text.split_once('=').expect("key/value");
            result.insert(key.to_owned(), value.to_owned());
        }
        result
    }

    fn chap_session(require_mutual: bool) -> (LoginSession, ChapSecret, Option<ChapSecret>) {
        let initiator_name = "iqn.1991-05.com.example:client0";
        let target_name = "iqn.2026-01.local.rustdisk:target0";
        let initiator_secret =
            ChapSecret::from_bytes(b"initiator-secret").expect("16-byte initiator secret");
        let target_secret = if require_mutual {
            Some(ChapSecret::from_bytes(b"target--secret!!").expect("16-byte target secret"))
        } else {
            None
        };
        let mut credentials = ChapCredentialStore::new();
        credentials
            .insert(initiator_name, initiator_secret.clone())
            .expect("provision initiator");
        let config = ChapAuthConfig::new(
            credentials,
            target_name,
            target_secret.clone(),
            require_mutual,
        )
        .expect("valid CHAP config");
        let session = LoginSession::new_with_chap(
            LoginPolicy {
                target_name: target_name.to_owned(),
                max_recv_data_segment_length: 262_144,
                allow_unauthenticated_loopback: false,
            },
            config,
        )
        .expect("create CHAP login session");
        (session, initiator_secret, target_secret)
    }

    fn chap_start(session: &mut LoginSession) -> IscsiPdu {
        let text = "InitiatorName=iqn.1991-05.com.example:client0\0TargetName=iqn.2026-01.local.rustdisk:target0\0SessionType=Normal\0AuthMethod=CHAP\0";
        session
            .handle_login_request(&request(0, 1, true, text))
            .expect("CHAP method selection")
    }

    fn chap_target_challenge(session: &mut LoginSession) -> (u8, [u8; 16]) {
        let response = session
            .handle_login_request(&request(0, 0, false, "CHAP_A=5\0"))
            .expect("CHAP algorithm negotiation");
        let parameters = response_parameters(&response);
        assert_eq!(parameters.get("CHAP_A").map(String::as_str), Some("5"));
        let identifier = parameters
            .get("CHAP_I")
            .expect("CHAP identifier")
            .parse::<u8>()
            .expect("decimal CHAP identifier");
        let challenge = decode_binary_value(parameters.get("CHAP_C").expect("CHAP challenge"), 16)
            .expect("valid challenge");
        (identifier, challenge.try_into().expect("16-byte challenge"))
    }

    #[test]
    fn security_stage_accepts_none_only_under_loopback_policy() {
        let mut session = session();
        let text = security_text("iqn.2026-01.local.rustdisk:target0", "CHAP,None");
        let response = session
            .handle_login_request(&request(0, 1, true, &text))
            .expect("security negotiation");

        assert_eq!(response.header()[0], 0x23);
        assert_eq!(session.stage(), LoginStage::Operational);
        assert_eq!(
            session.initiator_name(),
            Some("iqn.1991-05.com.example:client0")
        );
        assert_eq!(
            response_parameters(&response).get("AuthMethod").unwrap(),
            "None"
        );
    }

    #[test]
    fn operational_stage_transitions_to_full_feature_phase() {
        let mut session = session();
        let text = security_text("iqn.2026-01.local.rustdisk:target0", "None");
        session
            .handle_login_request(&request(0, 1, true, &text))
            .expect("security negotiation");

        let operational =
            "HeaderDigest=None\0DataDigest=None\0MaxConnections=1\0ErrorRecoveryLevel=0\0";
        let response = session
            .handle_login_request(&request(1, 3, true, operational))
            .expect("operational negotiation");

        assert_eq!(session.stage(), LoginStage::FullFeature);
        assert!(session.is_full_feature());
        assert_eq!(
            u16::from_be_bytes([response.header()[14], response.header()[15]]),
            1
        );
        let parameters = response_parameters(&response);
        assert_eq!(
            parameters.get("MaxRecvDataSegmentLength").unwrap(),
            "262144"
        );
        assert_eq!(parameters.get("InitialR2T").unwrap(), "Yes");
        assert_eq!(parameters.get("ImmediateData").unwrap(), "Yes");
        assert_eq!(parameters.get("FirstBurstLength").unwrap(), "65536");
        assert_eq!(parameters.get("MaxBurstLength").unwrap(), "262144");
        assert_eq!(parameters.get("MaxOutstandingR2T").unwrap(), "1");
    }

    #[test]
    fn operational_stage_records_and_validates_initiator_receive_limit() {
        let mut session = session();
        let security = security_text("iqn.2026-01.local.rustdisk:target0", "None");
        session
            .handle_login_request(&request(0, 1, true, &security))
            .expect("security stage");
        let operational = "HeaderDigest=None\0DataDigest=None\0MaxConnections=1\0ErrorRecoveryLevel=0\0MaxRecvDataSegmentLength=1024\0";
        session
            .handle_login_request(&request(1, 3, true, operational))
            .expect("operational stage");
        assert_eq!(session.initiator_max_recv_data_segment_length(), 1024);
    }

    #[test]
    fn operational_stage_rejects_unsupported_data_transfer_negotiation() {
        let mut session = session();
        let security = security_text("iqn.2026-01.local.rustdisk:target0", "None");
        session
            .handle_login_request(&request(0, 1, true, &security))
            .expect("security stage");
        let operational =
            "HeaderDigest=None\0DataDigest=None\0InitialR2T=Maybe\0ImmediateData=Yes\0";
        assert_eq!(
            session.handle_login_request(&request(1, 3, true, operational)),
            Err(LoginError::InvalidParameter("InitialR2T"))
        );
        assert_eq!(session.stage(), LoginStage::Operational);
    }

    #[test]
    fn operational_stage_uses_minimum_burst_limits_and_can_disable_immediate_data() {
        let mut session = session();
        let security = security_text("iqn.2026-01.local.rustdisk:target0", "None");
        session
            .handle_login_request(&request(0, 1, true, &security))
            .expect("security stage");

        let operational = "HeaderDigest=None\0DataDigest=None\0InitialR2T=No\0ImmediateData=No\0FirstBurstLength=8192\0MaxBurstLength=65536\0MaxOutstandingR2T=4\0";
        let response = session
            .handle_login_request(&request(1, 3, true, operational))
            .expect("operational stage");
        let parameters = response_parameters(&response);

        assert_eq!(parameters.get("InitialR2T").unwrap(), "Yes");
        assert_eq!(parameters.get("ImmediateData").unwrap(), "No");
        assert_eq!(parameters.get("FirstBurstLength").unwrap(), "8192");
        assert_eq!(parameters.get("MaxBurstLength").unwrap(), "65536");
        assert_eq!(parameters.get("MaxOutstandingR2T").unwrap(), "1");
        assert_eq!(session.first_burst_length(), 8192);
        assert_eq!(session.max_burst_length(), 65536);
        assert_eq!(session.max_outstanding_r2t(), 1);
        assert!(!session.immediate_data_enabled());
    }

    #[test]
    fn operational_stage_rejects_invalid_burst_limits() {
        let mut session = session();
        let security = security_text("iqn.2026-01.local.rustdisk:target0", "None");
        session
            .handle_login_request(&request(0, 1, true, &security))
            .expect("security stage");

        let operational = "HeaderDigest=None\0DataDigest=None\0FirstBurstLength=128\0";
        assert_eq!(
            session.handle_login_request(&request(1, 3, true, operational)),
            Err(LoginError::InvalidParameter("FirstBurstLength"))
        );
        assert_eq!(session.stage(), LoginStage::Operational);
    }

    #[test]
    fn operational_stage_rejects_too_small_initiator_receive_limit() {
        let mut session = session();
        let security = security_text("iqn.2026-01.local.rustdisk:target0", "None");
        session
            .handle_login_request(&request(0, 1, true, &security))
            .expect("security stage");
        let operational = "HeaderDigest=None\0DataDigest=None\0MaxRecvDataSegmentLength=128\0";
        assert_eq!(
            session.handle_login_request(&request(1, 3, true, operational)),
            Err(LoginError::InvalidParameter("MaxRecvDataSegmentLength"))
        );
        assert_eq!(session.stage(), LoginStage::Operational);
        assert_eq!(session.initiator_max_recv_data_segment_length(), 8192);
    }

    #[test]
    fn command_sequence_wraps_after_u32_max() {
        let mut session = session();
        let text = security_text("iqn.2026-01.local.rustdisk:target0", "None");
        let mut request = request(0, 1, true, &text);
        request.header_mut()[24..28].copy_from_slice(&u32::MAX.to_be_bytes());

        session
            .handle_login_request(&request)
            .expect("login CmdSN wraps");
        assert_eq!(session.stage(), LoginStage::Operational);
        assert_eq!(
            session.initiator_name(),
            Some("iqn.1991-05.com.example:client0")
        );
        assert_eq!(session.next_cmd_sn(), 0);
    }

    #[test]
    fn rejects_target_name_mismatch() {
        let mut session = session();
        let text = security_text("iqn.wrong:target", "None");
        assert_eq!(
            session.handle_login_request(&request(0, 1, true, &text)),
            Err(LoginError::TargetNameMismatch)
        );
    }

    #[test]
    fn rejects_login_without_none_authentication_offer() {
        let mut session = session();
        let text = security_text("iqn.2026-01.local.rustdisk:target0", "CHAP");
        assert_eq!(
            session.handle_login_request(&request(0, 1, true, &text)),
            Err(LoginError::UnsupportedAuthentication)
        );
    }

    #[test]
    fn chap_exchange_authenticates_initiator_and_target_before_operational_stage() {
        let (mut session, initiator_secret, target_secret) = chap_session(true);
        let method_response = chap_start(&mut session);
        assert_eq!(session.stage(), LoginStage::Security);
        assert_eq!(method_response.header()[1] & 0x80, 0);
        assert_eq!(
            response_parameters(&method_response)
                .get("AuthMethod")
                .map(String::as_str),
            Some("CHAP")
        );

        let (target_identifier, target_challenge) = chap_target_challenge(&mut session);
        let initiator_response =
            chap_md5_response(target_identifier, &initiator_secret, &target_challenge);
        let mutual_identifier = 73_u8;
        let mutual_challenge = [0xC3; 16];
        let final_text = format!(
            "CHAP_N=iqn.1991-05.com.example:client0\0CHAP_R={}\0CHAP_I={}\0CHAP_C={}\0",
            encode_binary_value(&initiator_response),
            mutual_identifier,
            encode_binary_value(&mutual_challenge),
        );
        let final_response = session
            .handle_login_request(&request(0, 1, true, &final_text))
            .expect("authenticate initiator and respond to mutual challenge");

        assert_eq!(session.stage(), LoginStage::Operational);
        assert!(final_response.header()[1] & 0x80 != 0);
        let parameters = response_parameters(&final_response);
        assert_eq!(
            parameters.get("CHAP_N").map(String::as_str),
            Some("iqn.2026-01.local.rustdisk:target0")
        );
        let target_response =
            decode_binary_value(parameters.get("CHAP_R").expect("target CHAP response"), 16)
                .expect("valid target response");
        let target_response: [u8; 16] = target_response.try_into().expect("response size");
        assert!(verify_chap_response(
            mutual_identifier,
            target_secret.as_ref().expect("target secret"),
            &mutual_challenge,
            &target_response,
        ));
    }

    #[test]
    fn chap_one_way_authentication_is_supported_when_mutual_is_optional() {
        let (mut session, initiator_secret, target_secret) = chap_session(false);
        assert!(target_secret.is_none());
        let method_response = chap_start(&mut session);
        assert_eq!(
            response_parameters(&method_response)
                .get("AuthMethod")
                .unwrap(),
            "CHAP"
        );
        let (identifier, challenge) = chap_target_challenge(&mut session);
        let response = chap_md5_response(identifier, &initiator_secret, &challenge);
        let text = format!(
            "CHAP_N=iqn.1991-05.com.example:client0\0CHAP_R={}\0",
            encode_binary_value(&response)
        );
        let login_response = session
            .handle_login_request(&request(0, 1, true, &text))
            .expect("one-way CHAP authentication");
        assert!(login_response.data_segment().is_empty());
        assert_eq!(session.stage(), LoginStage::Operational);
    }

    #[test]
    fn chap_rejects_wrong_secret_and_initiator_alias() {
        let (mut wrong_secret_session, _secret, _) = chap_session(false);
        chap_start(&mut wrong_secret_session);
        let (identifier, challenge) = chap_target_challenge(&mut wrong_secret_session);
        let wrong_secret =
            ChapSecret::from_bytes(b"wrong-secret-123").expect("16-byte incorrect secret");
        let wrong_response = chap_md5_response(identifier, &wrong_secret, &challenge);
        let text = format!(
            "CHAP_N=iqn.1991-05.com.example:client0\0CHAP_R={}\0",
            encode_binary_value(&wrong_response)
        );
        assert_eq!(
            wrong_secret_session.handle_login_request(&request(0, 1, true, &text)),
            Err(LoginError::ChapAuthenticationFailed)
        );
        assert_eq!(wrong_secret_session.stage(), LoginStage::Security);

        let (mut alias_session, secret, _) = chap_session(false);
        chap_start(&mut alias_session);
        let (identifier, challenge) = chap_target_challenge(&mut alias_session);
        let response = chap_md5_response(identifier, &secret, &challenge);
        let alias_text = format!(
            "CHAP_N=iqn.other:unauthorized-alias\0CHAP_R={}\0",
            encode_binary_value(&response)
        );
        assert_eq!(
            alias_session.handle_login_request(&request(0, 1, true, &alias_text)),
            Err(LoginError::ChapAuthenticationFailed)
        );
    }

    #[test]
    fn chap_requires_mutual_response_when_configured() {
        let (mut session, secret, _) = chap_session(true);
        chap_start(&mut session);
        let (identifier, challenge) = chap_target_challenge(&mut session);
        let response = chap_md5_response(identifier, &secret, &challenge);
        let text = format!(
            "CHAP_N=iqn.1991-05.com.example:client0\0CHAP_R={}\0",
            encode_binary_value(&response)
        );
        assert_eq!(
            session.handle_login_request(&request(0, 1, true, &text)),
            Err(LoginError::ChapAuthenticationFailed)
        );
        assert_eq!(session.stage(), LoginStage::Security);
    }

    #[test]
    fn chap_requires_algorithm_five() {
        let (mut session, _, _) = chap_session(false);
        chap_start(&mut session);
        assert_eq!(
            session.handle_login_request(&request(0, 0, false, "CHAP_A=7\0")),
            Err(LoginError::UnsupportedAuthentication)
        );
    }

    #[test]
    fn chap_config_requires_distinct_role_secrets() {
        let mut credentials = ChapCredentialStore::new();
        let shared = ChapSecret::from_bytes(b"shared--secret!!").expect("16-byte secret");
        credentials
            .insert("iqn.1991-05.com.example:client0", shared.clone())
            .expect("insert initiator secret");
        assert_eq!(
            ChapAuthConfig::new(
                credentials,
                "iqn.2026-01.local.rustdisk:target0",
                Some(shared),
                false,
            )
            .err(),
            Some(ChapError::SharedSecretBetweenRoles)
        );
    }

    #[test]
    fn chap_refuses_mutual_auth_without_a_target_secret() {
        let credentials = ChapCredentialStore::new();
        assert_eq!(
            ChapAuthConfig::new(
                credentials,
                "iqn.2026-01.local.rustdisk:target0",
                None,
                true,
            )
            .err(),
            Some(ChapError::MutualSecretRequired)
        );
    }

    #[test]
    fn refuses_unauthenticated_policy_without_loopback_guard() {
        let result = LoginSession::new(LoginPolicy {
            target_name: "iqn.2026-01.local.rustdisk:target0".to_owned(),
            max_recv_data_segment_length: 262_144,
            allow_unauthenticated_loopback: false,
        });
        assert_eq!(result.err(), Some(LoginError::AuthenticationRequired));
    }
}
