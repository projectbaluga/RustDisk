//! Initiator-to-overlay routing for isolated RustDisk client disks.
//!
//! A registry is immutable after construction. Each accepted initiator gets a
//! newly opened SCSI target backed by its own overlay and journal, while
//! multiple clients may intentionally share the same read-only base image.

use std::collections::{BTreeMap, HashSet};
use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rustdisk_image::cow::{CowDisk, CowDiskError, OverlayMode};

use crate::scsi::ScsiTarget;

/// Storage configuration for one iSCSI initiator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientDiskConfig {
    /// Exact InitiatorName negotiated during iSCSI login.
    pub initiator_name: String,
    /// Shared immutable raw base image.
    pub base_image_path: PathBuf,
    /// Private per-client writable overlay.
    pub overlay_path: PathBuf,
    /// Private per-client transaction journal.
    pub journal_path: PathBuf,
    /// Logical block size exposed to this client.
    pub logical_block_size_bytes: u32,
    /// Whether this client's overlay persists after its session closes.
    pub overlay_mode: OverlayMode,
}

/// Errors while validating a client registry or opening a client target.
#[derive(Debug)]
pub enum ClientRegistryError {
    /// Initiator names must be non-empty and cannot contain NUL bytes.
    InvalidInitiatorName,
    /// Two client entries used the same InitiatorName.
    DuplicateInitiatorName(String),
    /// Mutable storage paths overlap each other or a base image.
    StoragePathConflict,
    /// No disk configuration exists for the authenticated initiator.
    UnknownInitiator(String),
    /// A configured client's COW disk could not be opened.
    Disk(CowDiskError),
    /// A configured storage path could not be normalized.
    Io(io::Error),
}

impl fmt::Display for ClientRegistryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "client registry error: {self:?}")
    }
}

impl Error for ClientRegistryError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Disk(error) => Some(error),
            Self::Io(error) => Some(error),
            Self::InvalidInitiatorName
            | Self::DuplicateInitiatorName(_)
            | Self::StoragePathConflict
            | Self::UnknownInitiator(_) => None,
        }
    }
}

/// Validated mapping from iSCSI initiators to independent client disks.
#[derive(Debug, Default)]
pub struct ClientTargetRegistry {
    clients: BTreeMap<String, ClientDiskConfig>,
}

impl ClientTargetRegistry {
    /// Validates all identities and storage paths before accepting the registry.
    ///
    /// Base images may be shared. Overlay and journal paths must be unique
    /// across all clients and must not alias any configured base image.
    pub fn new(
        configs: impl IntoIterator<Item = ClientDiskConfig>,
    ) -> Result<Self, ClientRegistryError> {
        let mut clients = BTreeMap::new();
        let mut mutable_paths = HashSet::new();
        let mut base_paths = Vec::new();

        for mut config in configs {
            if config.initiator_name.trim().is_empty() || config.initiator_name.contains('\0') {
                return Err(ClientRegistryError::InvalidInitiatorName);
            }

            let base = normalized_path(&config.base_image_path).map_err(ClientRegistryError::Io)?;
            let overlay = normalized_path(&config.overlay_path).map_err(ClientRegistryError::Io)?;
            let journal = normalized_path(&config.journal_path).map_err(ClientRegistryError::Io)?;

            let base_key = storage_path_key(&base);
            let overlay_key = storage_path_key(&overlay);
            let journal_key = storage_path_key(&journal);
            if base_key == overlay_key
                || base_key == journal_key
                || overlay_key == journal_key
                || !mutable_paths.insert(overlay_key)
                || !mutable_paths.insert(journal_key)
            {
                return Err(ClientRegistryError::StoragePathConflict);
            }

            if clients.contains_key(&config.initiator_name) {
                return Err(ClientRegistryError::DuplicateInitiatorName(
                    config.initiator_name,
                ));
            }

            config.base_image_path = base.clone();
            config.overlay_path = overlay;
            config.journal_path = journal;
            base_paths.push(base_key);
            clients.insert(config.initiator_name.clone(), config);
        }

        if base_paths
            .iter()
            .any(|base_path| mutable_paths.contains(base_path))
        {
            return Err(ClientRegistryError::StoragePathConflict);
        }

        Ok(Self { clients })
    }

    /// Returns the number of configured initiators.
    #[must_use]
    pub fn len(&self) -> usize {
        self.clients.len()
    }

    /// Returns true when no initiators are configured.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.clients.is_empty()
    }

    /// Opens a fresh SCSI target for the exact authenticated initiator name.
    ///
    /// Each call acquires that client's journal lock. A second simultaneous
    /// session for the same client is rejected by the storage lock instead of
    /// sharing a writable overlay handle.
    pub fn open_target(&self, initiator_name: &str) -> Result<ScsiTarget, ClientRegistryError> {
        let config = self
            .clients
            .get(initiator_name)
            .ok_or_else(|| ClientRegistryError::UnknownInitiator(initiator_name.to_owned()))?;

        let disk = CowDisk::open(
            &config.base_image_path,
            &config.overlay_path,
            &config.journal_path,
            config.logical_block_size_bytes,
            config.overlay_mode,
        )
        .map_err(ClientRegistryError::Disk)?;

        Ok(ScsiTarget::new(disk))
    }
}

fn storage_path_key(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(path.to_string_lossy().to_lowercase())
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

fn normalized_path(path: &Path) -> io::Result<PathBuf> {
    if path.exists() {
        return fs::canonicalize(path);
    }

    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "storage path must name a file")
    })?;
    Ok(fs::canonicalize(parent)?.join(file_name))
}

#[cfg(test)]
mod tests {
    use super::{ClientDiskConfig, ClientRegistryError, ClientTargetRegistry};
    use rustdisk_image::cow::OverlayMode;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct Files {
        base: PathBuf,
        overlay_a: PathBuf,
        journal_a: PathBuf,
        overlay_b: PathBuf,
        journal_b: PathBuf,
    }

    impl Files {
        fn new() -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let stem = format!("rustdisk-client-registry-{}-{id}", std::process::id());
            let root = std::env::temp_dir();
            let base = root.join(format!("{stem}.base"));
            fs::write(&base, vec![0x4B; 4096]).expect("create shared base");
            Self {
                overlay_a: root.join(format!("{stem}.a.overlay")),
                journal_a: root.join(format!("{stem}.a.journal")),
                overlay_b: root.join(format!("{stem}.b.overlay")),
                journal_b: root.join(format!("{stem}.b.journal")),
                base,
            }
        }

        fn config(
            &self,
            initiator_name: &str,
            overlay_path: PathBuf,
            journal_path: PathBuf,
        ) -> ClientDiskConfig {
            ClientDiskConfig {
                initiator_name: initiator_name.to_owned(),
                base_image_path: self.base.clone(),
                overlay_path,
                journal_path,
                logical_block_size_bytes: 512,
                overlay_mode: OverlayMode::Persistent,
            }
        }
    }

    impl Drop for Files {
        fn drop(&mut self) {
            for path in [
                &self.base,
                &self.overlay_a,
                &self.journal_a,
                &self.overlay_b,
                &self.journal_b,
            ] {
                let _ = fs::remove_file(path);
            }
        }
    }

    fn cdb10(opcode: u8, lba: u32) -> [u8; 10] {
        let mut cdb = [0_u8; 10];
        cdb[0] = opcode;
        cdb[2..6].copy_from_slice(&lba.to_be_bytes());
        cdb[8] = 1;
        cdb
    }

    #[test]
    fn routes_clients_to_isolated_persistent_overlays() {
        let files = Files::new();
        let registry = ClientTargetRegistry::new([
            files.config(
                "iqn.rustdisk:client-a",
                files.overlay_a.clone(),
                files.journal_a.clone(),
            ),
            files.config(
                "iqn.rustdisk:client-b",
                files.overlay_b.clone(),
                files.journal_b.clone(),
            ),
        ])
        .expect("create registry");
        assert_eq!(registry.len(), 2);

        let mut client_a = registry
            .open_target("iqn.rustdisk:client-a")
            .expect("open client A");
        let write = cdb10(0x2A, 3);
        assert_eq!(
            client_a.execute(&write, &[0xA6; 512]).status,
            super::super::scsi::ScsiStatus::Good
        );
        drop(client_a);

        let mut client_b = registry
            .open_target("iqn.rustdisk:client-b")
            .expect("open client B");
        let read = cdb10(0x28, 3);
        let response = client_b.execute(&read, &[]);
        assert_eq!(response.status, super::super::scsi::ScsiStatus::Good);
        assert_eq!(response.data, vec![0x4B; 512]);
        drop(client_b);

        let mut client_a = registry
            .open_target("iqn.rustdisk:client-a")
            .expect("reopen client A");
        let response = client_a.execute(&read, &[]);
        assert_eq!(response.status, super::super::scsi::ScsiStatus::Good);
        assert_eq!(response.data, vec![0xA6; 512]);
    }

    #[test]
    fn rejects_shared_mutable_paths_between_clients() {
        let files = Files::new();
        let registry = ClientTargetRegistry::new([
            files.config(
                "iqn.rustdisk:client-a",
                files.overlay_a.clone(),
                files.journal_a.clone(),
            ),
            files.config(
                "iqn.rustdisk:client-b",
                files.overlay_a.clone(),
                files.journal_b.clone(),
            ),
        ]);
        assert!(matches!(
            registry,
            Err(ClientRegistryError::StoragePathConflict)
        ));
    }

    #[test]
    fn rejects_unknown_initiators() {
        let files = Files::new();
        let registry = ClientTargetRegistry::new([files.config(
            "iqn.rustdisk:client-a",
            files.overlay_a.clone(),
            files.journal_a.clone(),
        )])
        .expect("create registry");

        assert!(matches!(
            registry.open_target("iqn.rustdisk:unknown"),
            Err(ClientRegistryError::UnknownInitiator(_))
        ));
    }

    #[cfg(windows)]
    #[test]
    fn detects_case_insensitive_storage_path_aliases_on_windows() {
        let files = Files::new();
        let alternate_overlay =
            PathBuf::from(files.overlay_a.to_string_lossy().to_uppercase());
        let registry = ClientTargetRegistry::new([
            files.config(
                "iqn.rustdisk:client-a",
                files.overlay_a.clone(),
                files.journal_a.clone(),
            ),
            files.config(
                "iqn.rustdisk:client-b",
                alternate_overlay,
                files.journal_b.clone(),
            ),
        ]);

        assert!(matches!(
            registry,
            Err(ClientRegistryError::StoragePathConflict)
        ));
    }

    #[test]
    fn prevents_two_simultaneous_targets_for_the_same_initiator() {
        let files = Files::new();
        let registry = ClientTargetRegistry::new([files.config(
            "iqn.rustdisk:client-a",
            files.overlay_a.clone(),
            files.journal_a.clone(),
        )])
        .expect("create registry");

        let first = registry
            .open_target("iqn.rustdisk:client-a")
            .expect("open first client session");
        assert!(matches!(
            registry.open_target("iqn.rustdisk:client-a"),
            Err(ClientRegistryError::Disk(_))
        ));

        drop(first);
        registry
            .open_target("iqn.rustdisk:client-a")
            .expect("reopen client after first session closes");
    }

    #[test]
    fn rejects_duplicate_initiator_names() {
        let files = Files::new();
        let registry = ClientTargetRegistry::new([
            files.config(
                "iqn.rustdisk:client-a",
                files.overlay_a.clone(),
                files.journal_a.clone(),
            ),
            files.config(
                "iqn.rustdisk:client-a",
                files.overlay_b.clone(),
                files.journal_b.clone(),
            ),
        ]);
        assert!(matches!(
            registry,
            Err(ClientRegistryError::DuplicateInitiatorName(_))
        ));
    }
}
