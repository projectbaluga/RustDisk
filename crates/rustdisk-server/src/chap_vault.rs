//! Protected Windows Credential Manager storage for iSCSI CHAP secrets.
//!
//! The credential identifier is a stable digest of the complete identity tuple.
//! Every stored record repeats the full target, initiator, and role fields, and
//! loads verify them exactly. Any digest collision or malformed record fails
//! closed rather than returning a different credential.

use std::fmt;

use crate::chap::{ChapAuthConfig, ChapCredentialStore, ChapSecret};

#[cfg(any(windows, test))]
use crate::chap::CHAP_SECRET_BYTES;

#[cfg(windows)]
const CREDENTIAL_SERVICE: &str = "com.projectbaluga.rustdisk.iscsi.chap.v1";
#[cfg(any(windows, test))]
const RECORD_MAGIC: &[u8; 8] = b"RDSCHAP1";
#[cfg(any(windows, test))]
const MAX_IQN_BYTES: usize = 223;
#[cfg(any(windows, test))]
const RECORD_FIXED_BYTES: usize = RECORD_MAGIC.len() + 1 + 2 + 2 + CHAP_SECRET_BYTES;

/// Errors returned by the protected CHAP credential provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChapVaultError {
    /// Native Windows Credential Manager is not available on this platform.
    UnsupportedPlatform,
    /// The target or initiator identity is empty, contains NUL, or exceeds 223 bytes.
    InvalidIdentity,
    /// No matching credential exists.
    CredentialNotFound,
    /// The short native-store key resolves to a different full identity.
    CredentialKeyCollision,
    /// The stored binary credential record is malformed.
    InvalidCredentialRecord,
    /// The operating-system credential store could not be accessed or updated.
    StoreUnavailable,
    /// The in-memory credential policy could not be constructed.
    InvalidAuthenticationPolicy,
}

impl fmt::Display for ChapVaultError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::UnsupportedPlatform => "Windows Credential Manager is unavailable",
            Self::InvalidIdentity => "invalid iSCSI credential identity",
            Self::CredentialNotFound => "iSCSI CHAP credential was not found",
            Self::CredentialKeyCollision => "credential key collision; refusing unsafe lookup",
            Self::InvalidCredentialRecord => "stored iSCSI CHAP record is malformed",
            Self::StoreUnavailable => "Windows Credential Manager operation failed",
            Self::InvalidAuthenticationPolicy => "invalid iSCSI CHAP authentication policy",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for ChapVaultError {}

/// Windows Credential Manager vault for binary CHAP secrets.
///
/// All native entry operations are serialized within this process because
/// platform credential stores do not promise ordering for concurrent access
/// to the same entry. Windows Credential Manager still applies the current
/// Windows user's credential-store access boundary.
#[derive(Debug, Clone, Copy, Default)]
pub struct WindowsChapCredentialVault;

impl WindowsChapCredentialVault {
    /// Creates a handle to the current Windows user's credential vault.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// Stores the secret for an exact target and InitiatorName pair.
    pub fn store_initiator_secret(
        &self,
        target_name: &str,
        initiator_name: &str,
        secret: &ChapSecret,
    ) -> Result<(), ChapVaultError> {
        #[cfg(windows)]
        {
            let identity = CredentialIdentity::initiator(target_name, initiator_name)?;
            platform::store(&identity, secret)
        }
        #[cfg(not(windows))]
        {
            let _ = (target_name, initiator_name, secret);
            Err(ChapVaultError::UnsupportedPlatform)
        }
    }

    /// Loads the secret for an exact target and InitiatorName pair.
    pub fn load_initiator_secret(
        &self,
        target_name: &str,
        initiator_name: &str,
    ) -> Result<ChapSecret, ChapVaultError> {
        #[cfg(windows)]
        {
            let identity = CredentialIdentity::initiator(target_name, initiator_name)?;
            platform::load(&identity)
        }
        #[cfg(not(windows))]
        {
            let _ = (target_name, initiator_name);
            Err(ChapVaultError::UnsupportedPlatform)
        }
    }

    /// Stores the distinct target-side secret used for mutual CHAP.
    pub fn store_target_secret(
        &self,
        target_name: &str,
        secret: &ChapSecret,
    ) -> Result<(), ChapVaultError> {
        #[cfg(windows)]
        {
            let identity = CredentialIdentity::target(target_name)?;
            platform::store(&identity, secret)
        }
        #[cfg(not(windows))]
        {
            let _ = (target_name, secret);
            Err(ChapVaultError::UnsupportedPlatform)
        }
    }

    /// Loads the target-side secret used for mutual CHAP.
    pub fn load_target_secret(&self, target_name: &str) -> Result<ChapSecret, ChapVaultError> {
        #[cfg(windows)]
        {
            let identity = CredentialIdentity::target(target_name)?;
            platform::load(&identity)
        }
        #[cfg(not(windows))]
        {
            let _ = target_name;
            Err(ChapVaultError::UnsupportedPlatform)
        }
    }

    /// Removes one initiator credential after verifying its complete identity.
    pub fn remove_initiator_secret(
        &self,
        target_name: &str,
        initiator_name: &str,
    ) -> Result<(), ChapVaultError> {
        #[cfg(windows)]
        {
            let identity = CredentialIdentity::initiator(target_name, initiator_name)?;
            platform::remove(&identity)
        }
        #[cfg(not(windows))]
        {
            let _ = (target_name, initiator_name);
            Err(ChapVaultError::UnsupportedPlatform)
        }
    }

    /// Removes one target-side mutual-authentication credential.
    pub fn remove_target_secret(&self, target_name: &str) -> Result<(), ChapVaultError> {
        #[cfg(windows)]
        {
            let identity = CredentialIdentity::target(target_name)?;
            platform::remove(&identity)
        }
        #[cfg(not(windows))]
        {
            let _ = target_name;
            Err(ChapVaultError::UnsupportedPlatform)
        }
    }

    /// Builds a login policy from protected credentials for the listed initiators.
    ///
    /// The credential store is read by exact target and InitiatorName. Mutual
    /// authentication requires a separately provisioned target-side secret.
    pub fn load_auth_config(
        &self,
        target_name: &str,
        initiator_names: &[&str],
        require_mutual_authentication: bool,
    ) -> Result<ChapAuthConfig, ChapVaultError> {
        let mut credentials = ChapCredentialStore::new();
        for initiator_name in initiator_names {
            let secret = self.load_initiator_secret(target_name, initiator_name)?;
            credentials
                .insert(*initiator_name, secret)
                .map_err(|_| ChapVaultError::InvalidAuthenticationPolicy)?;
        }

        let target_secret = if require_mutual_authentication {
            Some(self.load_target_secret(target_name)?)
        } else {
            None
        };
        ChapAuthConfig::new(
            credentials,
            target_name,
            target_secret,
            require_mutual_authentication,
        )
        .map_err(|_| ChapVaultError::InvalidAuthenticationPolicy)
    }
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CredentialRole {
    Initiator = 1,
    Target = 2,
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy)]
struct CredentialIdentity<'a> {
    target_name: &'a str,
    initiator_name: &'a str,
    role: CredentialRole,
}

#[cfg(any(windows, test))]
impl<'a> CredentialIdentity<'a> {
    fn initiator(target_name: &'a str, initiator_name: &'a str) -> Result<Self, ChapVaultError> {
        validate_identity(target_name, false)?;
        validate_identity(initiator_name, false)?;
        Ok(Self {
            target_name,
            initiator_name,
            role: CredentialRole::Initiator,
        })
    }

    fn target(target_name: &'a str) -> Result<Self, ChapVaultError> {
        validate_identity(target_name, false)?;
        Ok(Self {
            target_name,
            initiator_name: "",
            role: CredentialRole::Target,
        })
    }
}

#[cfg(any(windows, test))]
fn validate_identity(value: &str, allow_empty: bool) -> Result<(), ChapVaultError> {
    if (!allow_empty && value.is_empty())
        || value.len() > MAX_IQN_BYTES
        || value.as_bytes().contains(&0)
    {
        return Err(ChapVaultError::InvalidIdentity);
    }
    Ok(())
}

#[cfg(any(windows, test))]
fn encode_record(identity: CredentialIdentity<'_>, secret: &ChapSecret) -> Vec<u8> {
    let target = identity.target_name.as_bytes();
    let initiator = identity.initiator_name.as_bytes();
    let mut record = Vec::with_capacity(RECORD_FIXED_BYTES + target.len() + initiator.len());
    record.extend_from_slice(RECORD_MAGIC);
    record.push(identity.role as u8);
    record.extend_from_slice(&(target.len() as u16).to_be_bytes());
    record.extend_from_slice(&(initiator.len() as u16).to_be_bytes());
    record.extend_from_slice(target);
    record.extend_from_slice(initiator);
    record.extend_from_slice(secret.as_bytes());
    record
}

#[cfg(any(windows, test))]
fn parse_record<'a>(
    record: &'a [u8],
    identity: CredentialIdentity<'_>,
) -> Result<&'a [u8], ChapVaultError> {
    if record.len() < RECORD_FIXED_BYTES || &record[..RECORD_MAGIC.len()] != RECORD_MAGIC {
        return Err(ChapVaultError::InvalidCredentialRecord);
    }

    let role = record[RECORD_MAGIC.len()];
    let target_len_start = RECORD_MAGIC.len() + 1;
    let target_len =
        u16::from_be_bytes([record[target_len_start], record[target_len_start + 1]]) as usize;
    let initiator_len_start = target_len_start + 2;
    let initiator_len =
        u16::from_be_bytes([record[initiator_len_start], record[initiator_len_start + 1]]) as usize;
    if target_len > MAX_IQN_BYTES
        || initiator_len > MAX_IQN_BYTES
        || target_len == 0
        || (role == CredentialRole::Initiator as u8 && initiator_len == 0)
        || (role == CredentialRole::Target as u8 && initiator_len != 0)
        || role != identity.role as u8
    {
        return Err(ChapVaultError::InvalidCredentialRecord);
    }

    let target_start = initiator_len_start + 2;
    let initiator_start = target_start
        .checked_add(target_len)
        .ok_or(ChapVaultError::InvalidCredentialRecord)?;
    let secret_start = initiator_start
        .checked_add(initiator_len)
        .ok_or(ChapVaultError::InvalidCredentialRecord)?;
    let record_end = secret_start
        .checked_add(CHAP_SECRET_BYTES)
        .ok_or(ChapVaultError::InvalidCredentialRecord)?;
    if record_end != record.len() {
        return Err(ChapVaultError::InvalidCredentialRecord);
    }

    if &record[target_start..initiator_start] != identity.target_name.as_bytes()
        || &record[initiator_start..secret_start] != identity.initiator_name.as_bytes()
    {
        return Err(ChapVaultError::CredentialKeyCollision);
    }
    Ok(&record[secret_start..record_end])
}

#[cfg(any(windows, test))]
fn credential_entry_name(identity: CredentialIdentity<'_>) -> String {
    // This digest only creates a short Windows Credential Manager lookup key.
    // It is not used to authenticate or protect the secret. The full identity
    // stored in the binary record is checked on every read/overwrite/delete.
    let target = identity.target_name.as_bytes();
    let initiator = identity.initiator_name.as_bytes();
    let mut input = Vec::with_capacity(16 + target.len() + initiator.len());
    input.extend_from_slice(b"RustDisk-CHAP-v1");
    input.push(identity.role as u8);
    input.extend_from_slice(&(target.len() as u16).to_be_bytes());
    input.extend_from_slice(target);
    input.extend_from_slice(&(initiator.len() as u16).to_be_bytes());
    input.extend_from_slice(initiator);
    let digest = md5::compute(input).0;
    let digest_text = crate::chap::encode_binary_value(&digest);
    format!(
        "chap-v1-{}-{}",
        u8::from(identity.role == CredentialRole::Target),
        &digest_text[2..]
    )
}

#[cfg(windows)]
mod platform {
    use std::sync::Mutex;

    use keyring::{Entry, Error as KeyringError};
    use zeroize::Zeroize;

    use super::{
        ChapSecret, ChapVaultError, CredentialIdentity, credential_entry_name, encode_record,
        parse_record,
    };

    static CREDENTIAL_MANAGER_LOCK: Mutex<()> = Mutex::new(());

    fn entry(identity: CredentialIdentity<'_>) -> Result<Entry, ChapVaultError> {
        Entry::new(super::CREDENTIAL_SERVICE, &credential_entry_name(identity))
            .map_err(|_| ChapVaultError::StoreUnavailable)
    }

    pub(super) fn store(
        identity: &CredentialIdentity<'_>,
        secret: &ChapSecret,
    ) -> Result<(), ChapVaultError> {
        let _guard = CREDENTIAL_MANAGER_LOCK
            .lock()
            .map_err(|_| ChapVaultError::StoreUnavailable)?;
        let entry = entry(*identity)?;
        match entry.get_secret() {
            Ok(mut existing) => {
                let result = parse_record(&existing, *identity).map(|_| ());
                existing.zeroize();
                result?;
            }
            Err(KeyringError::NoEntry) => {}
            Err(_) => return Err(ChapVaultError::StoreUnavailable),
        }

        let mut record = encode_record(*identity, secret);
        let result = entry
            .set_secret(&record)
            .map_err(|_| ChapVaultError::StoreUnavailable);
        record.zeroize();
        result
    }

    pub(super) fn load(identity: &CredentialIdentity<'_>) -> Result<ChapSecret, ChapVaultError> {
        let _guard = CREDENTIAL_MANAGER_LOCK
            .lock()
            .map_err(|_| ChapVaultError::StoreUnavailable)?;
        let entry = entry(*identity)?;
        let mut record = entry.get_secret().map_err(|error| match error {
            KeyringError::NoEntry => ChapVaultError::CredentialNotFound,
            _ => ChapVaultError::StoreUnavailable,
        })?;
        let result = parse_record(&record, *identity).and_then(|bytes| {
            ChapSecret::from_bytes(bytes).map_err(|_| ChapVaultError::InvalidCredentialRecord)
        });
        record.zeroize();
        result
    }

    pub(super) fn remove(identity: &CredentialIdentity<'_>) -> Result<(), ChapVaultError> {
        let _guard = CREDENTIAL_MANAGER_LOCK
            .lock()
            .map_err(|_| ChapVaultError::StoreUnavailable)?;
        let entry = entry(*identity)?;
        let mut record = match entry.get_secret() {
            Ok(record) => record,
            Err(KeyringError::NoEntry) => return Ok(()),
            Err(_) => return Err(ChapVaultError::StoreUnavailable),
        };
        let verification = parse_record(&record, *identity).map(|_| ());
        record.zeroize();
        verification?;
        entry
            .delete_credential()
            .map_err(|_| ChapVaultError::StoreUnavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ChapVaultError, CredentialIdentity, CredentialRole, credential_entry_name, encode_record,
        parse_record, validate_identity,
    };
    use crate::chap::ChapSecret;

    #[test]
    fn credential_record_round_trips_exact_identity_and_secret() {
        let identity = CredentialIdentity::initiator(
            "iqn.2026-01.local.rustdisk:target0",
            "iqn.1991-05.com.example:pc01",
        )
        .expect("valid identity");
        let secret = ChapSecret::from_bytes(b"0123456789abcdef").expect("secret");
        let record = encode_record(identity, &secret);
        let parsed = parse_record(&record, identity).expect("matching record");
        assert_eq!(parsed, secret.as_bytes());
    }

    #[test]
    fn credential_record_refuses_role_or_identity_mismatch() {
        let first = CredentialIdentity::initiator(
            "iqn.2026-01.local.rustdisk:target0",
            "iqn.1991-05.com.example:pc01",
        )
        .expect("valid identity");
        let second = CredentialIdentity::initiator(
            "iqn.2026-01.local.rustdisk:target0",
            "iqn.1991-05.com.example:pc02",
        )
        .expect("valid identity");
        let secret = ChapSecret::from_bytes(b"0123456789abcdef").expect("secret");
        let record = encode_record(first, &secret);
        assert_eq!(
            parse_record(&record, second),
            Err(ChapVaultError::CredentialKeyCollision)
        );
    }

    #[test]
    fn credential_record_rejects_corrupt_lengths_and_magic() {
        let identity =
            CredentialIdentity::target("iqn.2026-01.local.rustdisk:target0").expect("valid target");
        let secret = ChapSecret::from_bytes(b"0123456789abcdef").expect("secret");
        let mut record = encode_record(identity, &secret);
        record[0] ^= 1;
        assert_eq!(
            parse_record(&record, identity),
            Err(ChapVaultError::InvalidCredentialRecord)
        );
        record = encode_record(identity, &secret);
        record[8] = 1; // Initiator record with empty initiator is invalid.
        assert_eq!(
            parse_record(&record, identity),
            Err(ChapVaultError::InvalidCredentialRecord)
        );
    }

    #[test]
    fn credential_entry_names_are_stable_and_separate_roles() {
        let initiator = CredentialIdentity::initiator(
            "iqn.2026-01.local.rustdisk:target0",
            "iqn.1991-05.com.example:pc01",
        )
        .expect("valid initiator");
        let target =
            CredentialIdentity::target("iqn.2026-01.local.rustdisk:target0").expect("valid target");
        assert_eq!(
            credential_entry_name(initiator),
            credential_entry_name(initiator)
        );
        assert_ne!(
            credential_entry_name(initiator),
            credential_entry_name(target)
        );
    }

    #[test]
    fn identities_are_bounded_and_nul_free() {
        assert!(validate_identity("", false).is_err());
        assert!(validate_identity("iqn.test\0bad", false).is_err());
        assert!(validate_identity(&"x".repeat(224), false).is_err());
    }

    #[cfg(not(windows))]
    #[test]
    fn windows_vault_fails_closed_on_other_platforms() {
        let vault = super::WindowsChapCredentialVault::new();
        let secret = ChapSecret::from_bytes(b"0123456789abcdef").expect("secret");
        assert_eq!(
            vault.store_initiator_secret(
                "iqn.2026-01.local.rustdisk:target0",
                "iqn.1991-05.com.example:pc01",
                &secret
            ),
            Err(ChapVaultError::UnsupportedPlatform)
        );
        assert_eq!(
            vault
                .load_initiator_secret(
                    "iqn.2026-01.local.rustdisk:target0",
                    "iqn.1991-05.com.example:pc01"
                )
                .err(),
            Some(ChapVaultError::UnsupportedPlatform)
        );
    }
}
