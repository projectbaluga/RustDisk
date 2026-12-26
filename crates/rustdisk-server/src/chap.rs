//! iSCSI CHAP-MD5 primitives.
//!
//! MD5 is implemented only for RFC 7143 interoperability. It is not used for
//! password storage, signatures, or any new security protocol. CHAP does not
//! encrypt the iSCSI data stream.

use std::collections::BTreeMap;
use std::fmt;

use subtle::ConstantTimeEq;
use zeroize::Zeroize;

/// iSCSI CHAP-MD5 secret size: 128 bits.
pub const CHAP_SECRET_BYTES: usize = 16;
/// CHAP-MD5 response size.
pub const CHAP_RESPONSE_BYTES: usize = 16;
/// CHAP-MD5 algorithm identifier required by the iSCSI profile.
pub const CHAP_MD5_ALGORITHM: u32 = 5;

/// CHAP credential and verification failures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChapError {
    /// Invalid or empty initiator identity.
    InvalidInitiatorName,
    /// CHAP secrets must contain exactly 16 bytes.
    InvalidSecretLength,
    /// No secret is provisioned for the exact initiator identity.
    UnknownInitiator,
    /// The operating system cryptographic random source failed.
    EntropyUnavailable,
    /// The target identity is empty or malformed.
    InvalidTargetName,
    /// Mutual CHAP requires a separately provisioned target secret.
    MutualSecretRequired,
    /// Initiator and target authentication must use different secrets.
    SharedSecretBetweenRoles,
    /// A CHAP binary value is malformed or has the wrong length.
    InvalidBinaryValue,
}

impl fmt::Display for ChapError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::InvalidInitiatorName => "invalid CHAP initiator name",
            Self::InvalidSecretLength => "CHAP secret must be exactly 16 bytes",
            Self::UnknownInitiator => "no CHAP credential configured for initiator",
            Self::EntropyUnavailable => "operating-system cryptographic random source failed",
            Self::InvalidTargetName => "invalid CHAP target name",
            Self::MutualSecretRequired => "mutual CHAP requires a target secret",
            Self::SharedSecretBetweenRoles => "initiator and target CHAP secrets must differ",
            Self::InvalidBinaryValue => "invalid CHAP binary value",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for ChapError {}

/// A 128-bit CHAP secret held in memory and wiped when dropped.
///
/// Debug output is redacted, and there is no public accessor for its bytes.
pub struct ChapSecret([u8; CHAP_SECRET_BYTES]);

impl ChapSecret {
    /// Generates a fresh 128-bit secret from the operating-system CSPRNG.
    pub fn generate() -> Result<Self, ChapError> {
        let mut bytes = [0_u8; CHAP_SECRET_BYTES];
        if getrandom::fill(&mut bytes).is_err() {
            bytes.zeroize();
            return Err(ChapError::EntropyUnavailable);
        }
        Ok(Self(bytes))
    }

    /// Returns a one-time provisioning representation for an interactive operator.
    ///
    /// Callers must avoid logs, shell history, and redirected output. Normal
    /// authentication never needs to reveal a stored secret.
    #[must_use]
    pub fn expose_once(&self) -> String {
        encode_binary_value(&self.0)
    }

    /// Creates a secret from exactly 16 externally generated random bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ChapError> {
        let secret = bytes
            .try_into()
            .map_err(|_| ChapError::InvalidSecretLength)?;
        Ok(Self(secret))
    }
}

impl Clone for ChapSecret {
    fn clone(&self) -> Self {
        Self(self.0)
    }
}

impl ChapSecret {
    #[cfg(any(windows, test))]
    pub(crate) const fn as_bytes(&self) -> &[u8; CHAP_SECRET_BYTES] {
        &self.0
    }
}

impl Drop for ChapSecret {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl ChapSecret {
    fn constant_time_eq(&self, other: &Self) -> bool {
        bool::from(self.0.ct_eq(&other.0))
    }
}

impl fmt::Debug for ChapSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ChapSecret([REDACTED])")
    }
}

/// In-memory exact-InitiatorName to CHAP-secret mapping.
///
/// This is a primitive for tests and a future protected credential provider.
/// It is not persistent and must not be populated from plaintext server config.
#[derive(Debug, Clone, Default)]
pub struct ChapCredentialStore {
    credentials: BTreeMap<String, ChapSecret>,
}

impl ChapCredentialStore {
    /// Creates an empty credential store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds or replaces a credential for an exact InitiatorName.
    pub fn insert(
        &mut self,
        initiator_name: impl Into<String>,
        secret: ChapSecret,
    ) -> Result<(), ChapError> {
        let initiator_name = initiator_name.into();
        if initiator_name.trim().is_empty() || initiator_name.contains('\0') {
            return Err(ChapError::InvalidInitiatorName);
        }
        self.credentials.insert(initiator_name, secret);
        Ok(())
    }

    /// Returns the secret mapped to the exact InitiatorName.
    pub fn get(&self, initiator_name: &str) -> Result<&ChapSecret, ChapError> {
        self.credentials
            .get(initiator_name)
            .ok_or(ChapError::UnknownInitiator)
    }

    /// Returns the number of configured credentials.
    #[must_use]
    pub fn len(&self) -> usize {
        self.credentials.len()
    }

    /// Returns true when no credentials are provisioned.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.credentials.is_empty()
    }

    fn contains_secret(&self, candidate: &ChapSecret) -> bool {
        self.credentials
            .values()
            .any(|secret| secret.constant_time_eq(candidate))
    }
}

/// Complete CHAP identity and credential policy for one target.
///
/// Initiator and target authentication use separate secrets. The target
/// secret is used only when the initiator requests mutual authentication.
#[derive(Debug, Clone)]
pub struct ChapAuthConfig {
    initiator_credentials: ChapCredentialStore,
    target_name: String,
    target_secret: Option<ChapSecret>,
    require_mutual_authentication: bool,
}

impl ChapAuthConfig {
    /// Creates a CHAP policy after validating target identity and secret roles.
    pub fn new(
        initiator_credentials: ChapCredentialStore,
        target_name: impl Into<String>,
        target_secret: Option<ChapSecret>,
        require_mutual_authentication: bool,
    ) -> Result<Self, ChapError> {
        let target_name = target_name.into();
        if target_name.trim().is_empty() || target_name.contains('\0') {
            return Err(ChapError::InvalidTargetName);
        }
        if require_mutual_authentication && target_secret.is_none() {
            return Err(ChapError::MutualSecretRequired);
        }
        if target_secret
            .as_ref()
            .is_some_and(|secret| initiator_credentials.contains_secret(secret))
        {
            return Err(ChapError::SharedSecretBetweenRoles);
        }
        Ok(Self {
            initiator_credentials,
            target_name,
            target_secret,
            require_mutual_authentication,
        })
    }

    pub(crate) fn initiator_secret(&self, name: &str) -> Result<&ChapSecret, ChapError> {
        self.initiator_credentials.get(name)
    }

    pub(crate) fn target_name(&self) -> &str {
        &self.target_name
    }

    pub(crate) fn target_secret(&self) -> Option<&ChapSecret> {
        self.target_secret.as_ref()
    }

    pub(crate) const fn require_mutual_authentication(&self) -> bool {
        self.require_mutual_authentication
    }
}

/// One target-generated CHAP challenge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapChallenge {
    identifier: u8,
    value: [u8; CHAP_RESPONSE_BYTES],
}

impl Drop for ChapChallenge {
    fn drop(&mut self) {
        self.value.zeroize();
    }
}

impl ChapChallenge {
    /// Generates a random identifier and 128-bit challenge from the OS CSPRNG.
    pub fn generate() -> Result<Self, ChapError> {
        let mut random = [0_u8; CHAP_RESPONSE_BYTES + 1];
        if getrandom::fill(&mut random).is_err() {
            random.zeroize();
            return Err(ChapError::EntropyUnavailable);
        }
        let identifier = random[0];
        let mut value = [0_u8; CHAP_RESPONSE_BYTES];
        value.copy_from_slice(&random[1..]);
        random.zeroize();
        Ok(Self { identifier, value })
    }

    /// Returns the one-byte CHAP identifier.
    #[must_use]
    pub const fn identifier(&self) -> u8 {
        self.identifier
    }

    /// Returns the 128-bit challenge.
    #[must_use]
    pub const fn value(&self) -> &[u8; CHAP_RESPONSE_BYTES] {
        &self.value
    }

    /// Returns the RFC 7143 hexadecimal binary-value representation.
    #[must_use]
    pub fn encoded_value(&self) -> String {
        encode_binary_value(&self.value)
    }
}

/// Computes RFC 1994 CHAP-MD5: MD5(identifier | secret | challenge).
///
/// MD5 is used only for mandatory legacy iSCSI protocol interoperability.
#[must_use]
pub fn chap_md5_response(
    identifier: u8,
    secret: &ChapSecret,
    challenge: &[u8; CHAP_RESPONSE_BYTES],
) -> [u8; CHAP_RESPONSE_BYTES] {
    let mut input = [0_u8; 1 + CHAP_SECRET_BYTES + CHAP_RESPONSE_BYTES];
    input[0] = identifier;
    input[1..1 + CHAP_SECRET_BYTES].copy_from_slice(&secret.0);
    input[1 + CHAP_SECRET_BYTES..].copy_from_slice(challenge);
    let response = md5::compute(input).0;
    input.zeroize();
    response
}

/// Compares a received CHAP response in constant time.
#[must_use]
pub fn verify_chap_response(
    identifier: u8,
    secret: &ChapSecret,
    challenge: &[u8; CHAP_RESPONSE_BYTES],
    received: &[u8; CHAP_RESPONSE_BYTES],
) -> bool {
    let expected = chap_md5_response(identifier, secret, challenge);
    bool::from(expected.ct_eq(received))
}

/// Encodes binary data using the iSCSI 0x-prefixed hexadecimal form.
#[must_use]
pub fn encode_binary_value(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(2 + bytes.len() * 2);
    encoded.push_str("0x");
    for byte in bytes {
        encoded.push(char::from(HEX[usize::from(byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    encoded
}

/// Decodes a 0x-prefixed hexadecimal binary value of the exact requested size.
pub fn decode_binary_value(value: &str, expected_length: usize) -> Result<Vec<u8>, ChapError> {
    let Some(hex) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    else {
        return Err(ChapError::InvalidBinaryValue);
    };
    if hex.len() != expected_length.saturating_mul(2) || !hex.is_ascii() {
        return Err(ChapError::InvalidBinaryValue);
    }

    let mut decoded = Vec::with_capacity(expected_length);
    for pair in hex.as_bytes().chunks_exact(2) {
        let high = decode_hex_nibble(pair[0]).ok_or(ChapError::InvalidBinaryValue)?;
        let low = decode_hex_nibble(pair[1]).ok_or(ChapError::InvalidBinaryValue)?;
        decoded.push((high << 4) | low);
    }
    Ok(decoded)
}

fn decode_hex_nibble(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CHAP_MD5_ALGORITHM, CHAP_RESPONSE_BYTES, CHAP_SECRET_BYTES, ChapChallenge,
        ChapCredentialStore, ChapError, ChapSecret, chap_md5_response, decode_binary_value,
        encode_binary_value, verify_chap_response,
    };

    #[test]
    fn implements_rfc_1994_chap_md5_response() {
        let secret = ChapSecret::from_bytes(b"0123456789abcdef").expect("valid 128-bit secret");
        let challenge: [u8; 16] = *b"abcdefghijklmnop";
        let response = chap_md5_response(1, &secret, &challenge);
        assert_eq!(
            encode_binary_value(&response),
            "0xe4aa91af7074bcdf3f370a0ddf9e6736"
        );
        assert_eq!(CHAP_MD5_ALGORITHM, 5);
        assert_eq!(CHAP_SECRET_BYTES, 16);
    }

    #[test]
    fn response_verification_rejects_wrong_identifier_and_digest() {
        let secret = ChapSecret::from_bytes(b"0123456789abcdef").expect("valid secret");
        let challenge: [u8; 16] = *b"abcdefghijklmnop";
        let response = chap_md5_response(7, &secret, &challenge);
        assert!(verify_chap_response(7, &secret, &challenge, &response));
        assert!(!verify_chap_response(8, &secret, &challenge, &response));
        let mut altered = response;
        altered[0] ^= 1;
        assert!(!verify_chap_response(7, &secret, &challenge, &altered));
    }

    #[test]
    fn challenge_uses_os_randomness_and_has_correct_wire_length() {
        let challenge = ChapChallenge::generate().expect("OS CSPRNG available");
        assert_eq!(challenge.value().len(), CHAP_RESPONSE_BYTES);
        assert_eq!(challenge.encoded_value().len(), 2 + 2 * CHAP_RESPONSE_BYTES);
        assert!(challenge.encoded_value().starts_with("0x"));
    }

    #[test]
    fn secret_has_fixed_length_and_redacted_debug_output() {
        assert_eq!(
            ChapSecret::from_bytes(b"too short").err(),
            Some(ChapError::InvalidSecretLength)
        );
        assert_eq!(
            ChapSecret::from_bytes(&[0xA5; 17]).err(),
            Some(ChapError::InvalidSecretLength)
        );
        let secret = ChapSecret::from_bytes(&[0x5A; 16]).expect("valid secret");
        assert_eq!(format!("{secret:?}"), "ChapSecret([REDACTED])");
    }

    #[test]
    fn credential_store_uses_exact_initiator_identity() {
        let mut store = ChapCredentialStore::new();
        store
            .insert(
                "iqn.2026-01.local.rustdisk:pc01",
                ChapSecret::from_bytes(b"0123456789abcdef").expect("valid secret"),
            )
            .expect("insert credential");
        assert_eq!(store.len(), 1);
        assert!(store.get("iqn.2026-01.local.rustdisk:pc01").is_ok());
        assert_eq!(
            store.get("iqn.2026-01.local.rustdisk:PC01").err(),
            Some(ChapError::UnknownInitiator)
        );
    }

    #[test]
    fn credential_store_rejects_empty_and_nul_identities() {
        let mut store = ChapCredentialStore::new();
        assert_eq!(
            store.insert(
                " ",
                ChapSecret::from_bytes(b"0123456789abcdef").expect("secret")
            ),
            Err(ChapError::InvalidInitiatorName)
        );
        assert_eq!(
            store.insert(
                "iqn.test\0bad",
                ChapSecret::from_bytes(b"0123456789abcdef").expect("secret")
            ),
            Err(ChapError::InvalidInitiatorName)
        );
    }

    #[test]
    fn binary_value_encoding_and_decoding_are_strict() {
        let original = [0x00, 0x01, 0xAB, 0xFF];
        let encoded = encode_binary_value(&original);
        assert_eq!(encoded, "0x0001abff");
        assert_eq!(decode_binary_value(&encoded, 4), Ok(original.to_vec()));
        assert_eq!(decode_binary_value("0X0001ABFF", 4), Ok(original.to_vec()));
        assert_eq!(
            decode_binary_value("0x0001ab", 4),
            Err(ChapError::InvalidBinaryValue)
        );
        assert_eq!(
            decode_binary_value("0x0001abgg", 4),
            Err(ChapError::InvalidBinaryValue)
        );
        assert_eq!(
            decode_binary_value("0001abff", 4),
            Err(ChapError::InvalidBinaryValue)
        );
    }
}
