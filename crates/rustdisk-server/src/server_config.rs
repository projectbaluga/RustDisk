//! Strict, dependency-free configuration loading for the RustDisk server.
//!
//! The configuration format uses one [server] section followed by one or more
//! [client] sections. Each client section maps one exact iSCSI InitiatorName to
//! its own overlay and journal paths.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use rustdisk_image::cow::OverlayMode;

use crate::clients::{ClientDiskConfig, ClientRegistryError, ClientTargetRegistry};

/// iSCSI authentication mode selected for the loopback service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthenticationMode {
    /// Development-only AuthMethod=None mode.
    None,
    /// CHAP-MD5 authentication backed by the Windows Credential Manager.
    Chap,
}

/// Validated settings needed to start the loopback iSCSI service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerConfig {
    /// Target IQN advertised and accepted during login.
    pub target_name: String,
    /// TCP port bound on IPv4 loopback only.
    pub port: u16,
    /// Maximum receive data segment length advertised by the target.
    pub max_recv_data_segment_length: u32,
    /// Login authentication mode.
    pub authentication: AuthenticationMode,
    /// Require mutual CHAP authentication when CHAP is selected.
    pub require_mutual_chap: bool,
    /// Configured per-initiator virtual disks.
    pub clients: Vec<ClientDiskConfig>,
}

/// Configuration parsing or file loading failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    /// One-based source line, or zero for a file-level failure.
    pub line: usize,
    /// Human-readable reason for the rejected configuration.
    pub message: String,
}

impl ConfigError {
    fn at(line: usize, message: impl Into<String>) -> Self {
        Self {
            line,
            message: message.into(),
        }
    }

    fn file(message: impl Into<String>) -> Self {
        Self::at(0, message)
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line == 0 {
            write!(formatter, "server configuration: {}", self.message)
        } else {
            write!(
                formatter,
                "server configuration line {}: {}",
                self.line, self.message
            )
        }
    }
}

impl Error for ConfigError {}

#[derive(Debug, Clone, Copy)]
enum Section {
    Server,
    Client(usize),
}

type Fields = BTreeMap<String, (String, usize)>;

impl ServerConfig {
    /// Parses configuration text.
    ///
    /// Comments are full lines beginning with '#'. Values are trimmed and are
    /// not quoted or escaped. Relative paths are kept relative to the current
    /// working directory; use load() to resolve paths relative to a config file.
    pub fn parse(source: &str) -> Result<Self, ConfigError> {
        let mut server_fields: Option<Fields> = None;
        let mut client_fields: Vec<Fields> = Vec::new();
        let mut current_section: Option<Section> = None;

        for (index, raw_line) in source.lines().enumerate() {
            let line_number = index + 1;
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }

            if line.starts_with('[') && line.ends_with(']') {
                match &line[1..line.len() - 1] {
                    "server" => {
                        if server_fields.is_some() {
                            return Err(ConfigError::at(line_number, "duplicate [server] section"));
                        }
                        server_fields = Some(BTreeMap::new());
                        current_section = Some(Section::Server);
                    }
                    "client" => {
                        if server_fields.is_none() {
                            return Err(ConfigError::at(
                                line_number,
                                "[server] must appear before [client]",
                            ));
                        }
                        let client_index = client_fields.len();
                        client_fields.push(BTreeMap::new());
                        current_section = Some(Section::Client(client_index));
                    }
                    other => {
                        return Err(ConfigError::at(
                            line_number,
                            format!("unknown section [{other}]"),
                        ));
                    }
                }
                continue;
            }

            let Some(section) = current_section else {
                return Err(ConfigError::at(
                    line_number,
                    "setting appears before a section header",
                ));
            };
            let (key, value) = line
                .split_once('=')
                .ok_or_else(|| ConfigError::at(line_number, "expected key=value setting"))?;
            let key = key.trim();
            let value = value.trim();
            if key.is_empty() || value.is_empty() {
                return Err(ConfigError::at(
                    line_number,
                    "setting key and value must not be empty",
                ));
            }

            let fields = match section {
                Section::Server => server_fields
                    .as_mut()
                    .ok_or_else(|| ConfigError::at(line_number, "missing [server] section"))?,
                Section::Client(client_index) => &mut client_fields[client_index],
            };
            if fields
                .insert(key.to_owned(), (value.to_owned(), line_number))
                .is_some()
            {
                return Err(ConfigError::at(
                    line_number,
                    format!("duplicate setting '{key}'"),
                ));
            }
        }

        let mut server =
            server_fields.ok_or_else(|| ConfigError::file("missing [server] section"))?;
        if client_fields.is_empty() {
            return Err(ConfigError::file(
                "at least one [client] section is required",
            ));
        }

        validate_keys(
            &server,
            &[
                "target_name",
                "port",
                "max_recv_data_segment_length",
                "authentication",
                "require_mutual_chap",
            ],
        )?;
        let target_name = take_required(&mut server, "target_name")?;
        if target_name.trim().is_empty() || target_name.contains('\0') {
            return Err(ConfigError::file(
                "target_name must be non-empty and cannot contain NUL",
            ));
        }
        let port = take_optional(&mut server, "port")
            .map(|(value, line)| {
                value
                    .parse::<u16>()
                    .map_err(|_| ConfigError::at(line, "port must be an integer from 0 to 65535"))
            })
            .transpose()?
            .unwrap_or(3260);
        let max_recv_data_segment_length =
            take_optional(&mut server, "max_recv_data_segment_length")
                .map(|(value, line)| {
                    let parsed = value.parse::<u32>().map_err(|_| {
                        ConfigError::at(
                            line,
                            "max_recv_data_segment_length must be a positive integer",
                        )
                    })?;
                    if !(512..=256 * 1024).contains(&parsed) {
                        return Err(ConfigError::at(
                            line,
                            "max_recv_data_segment_length must be between 512 and 262144",
                        ));
                    }
                    Ok(parsed)
                })
                .transpose()?
                .unwrap_or(256 * 1024);
        let authentication = match take_optional(&mut server, "authentication") {
            None => AuthenticationMode::None,
            Some((value, line)) => match value.as_str() {
                "none" => AuthenticationMode::None,
                "chap" => AuthenticationMode::Chap,
                _ => {
                    return Err(ConfigError::at(
                        line,
                        "authentication must be 'none' or 'chap'",
                    ));
                }
            },
        };
        let (require_mutual_chap, mutual_line) =
            take_optional(&mut server, "require_mutual_chap")
                .map(|(value, line)| {
                    let enabled = match value.as_str() {
                        "yes" => true,
                        "no" => false,
                        _ => {
                            return Err(ConfigError::at(
                                line,
                                "require_mutual_chap must be 'yes' or 'no'",
                            ));
                        }
                    };
                    Ok((enabled, line))
                })
                .transpose()?
                .unwrap_or((false, 0));
        if require_mutual_chap && authentication != AuthenticationMode::Chap {
            return Err(ConfigError::at(
                mutual_line,
                "require_mutual_chap=yes requires authentication=chap",
            ));
        }

        let mut clients = Vec::with_capacity(client_fields.len());
        for mut fields in client_fields {
            validate_keys(
                &fields,
                &[
                    "initiator_name",
                    "base_image",
                    "overlay",
                    "journal",
                    "logical_block_size_bytes",
                    "overlay_mode",
                ],
            )?;
            let initiator_name = take_required(&mut fields, "initiator_name")?;
            if initiator_name.trim().is_empty() || initiator_name.contains('\0') {
                return Err(ConfigError::file(
                    "initiator_name must be non-empty and cannot contain NUL",
                ));
            }
            let base_image_path = PathBuf::from(take_required(&mut fields, "base_image")?);
            let overlay_path = PathBuf::from(take_required(&mut fields, "overlay")?);
            let journal_path = PathBuf::from(take_required(&mut fields, "journal")?);
            let logical_block_size_bytes = take_optional(&mut fields, "logical_block_size_bytes")
                .map(|(value, line)| {
                    let parsed = value.parse::<u32>().map_err(|_| {
                        ConfigError::at(line, "logical block size must be a positive integer")
                    })?;
                    if parsed == 0 {
                        return Err(ConfigError::at(
                            line,
                            "logical block size must be greater than zero",
                        ));
                    }
                    Ok(parsed)
                })
                .transpose()?
                .unwrap_or(512);
            let overlay_mode = match take_optional(&mut fields, "overlay_mode") {
                None => OverlayMode::Persistent,
                Some((value, line)) => match value.as_str() {
                    "persistent" => OverlayMode::Persistent,
                    "disposable" => OverlayMode::Disposable,
                    _ => {
                        return Err(ConfigError::at(
                            line,
                            "overlay_mode must be 'persistent' or 'disposable'",
                        ));
                    }
                },
            };

            clients.push(ClientDiskConfig {
                initiator_name,
                base_image_path,
                overlay_path,
                journal_path,
                logical_block_size_bytes,
                overlay_mode,
            });
        }

        Ok(Self {
            target_name,
            port,
            max_recv_data_segment_length,
            authentication,
            require_mutual_chap,
            clients,
        })
    }

    /// Loads a configuration file and resolves relative storage paths against
    /// the directory containing that file.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let path = path.as_ref();
        let source = fs::read_to_string(path).map_err(|error| {
            ConfigError::file(format!("could not read {}: {error}", path.display()))
        })?;
        let mut config = Self::parse(&source)?;
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let base_directory = fs::canonicalize(parent).map_err(|error| {
            ConfigError::file(format!(
                "could not resolve config directory {}: {error}",
                parent.display()
            ))
        })?;

        for client in &mut config.clients {
            resolve_relative(&mut client.base_image_path, &base_directory);
            resolve_relative(&mut client.overlay_path, &base_directory);
            resolve_relative(&mut client.journal_path, &base_directory);
        }
        Ok(config)
    }

    /// Builds the validated initiator-to-overlay mapping.
    pub fn client_registry(&self) -> Result<ClientTargetRegistry, ClientRegistryError> {
        ClientTargetRegistry::new(self.clients.clone())
    }
}

fn resolve_relative(path: &mut PathBuf, base_directory: &Path) {
    if path.is_relative() {
        *path = base_directory.join(&*path);
    }
}

fn validate_keys(fields: &Fields, allowed: &[&str]) -> Result<(), ConfigError> {
    for (key, (_, line)) in fields {
        if !allowed.contains(&key.as_str()) {
            return Err(ConfigError::at(*line, format!("unknown setting '{key}'")));
        }
    }
    Ok(())
}

fn take_required(fields: &mut Fields, key: &str) -> Result<String, ConfigError> {
    fields
        .remove(key)
        .map(|(value, _)| value)
        .ok_or_else(|| ConfigError::file(format!("missing required setting '{key}'")))
}

fn take_optional(fields: &mut Fields, key: &str) -> Option<(String, usize)> {
    fields.remove(key)
}

#[cfg(test)]
mod tests {
    use super::{AuthenticationMode, ConfigError, ServerConfig};
    use rustdisk_image::cow::OverlayMode;

    const SAMPLE: &str = r#"
# RustDisk loopback server configuration.
[server]
target_name = iqn.2026-01.local.rustdisk:lab
port = 3260
max_recv_data_segment_length = 65536

[client]
initiator_name = iqn.2026-01.local.rustdisk:pc01
base_image = images/windows11.img
overlay = clients/pc01.overlay
journal = clients/pc01.journal
logical_block_size_bytes = 512
overlay_mode = persistent

[client]
initiator_name = iqn.2026-01.local.rustdisk:pc02
base_image = images/windows11.img
overlay = clients/pc02.overlay
journal = clients/pc02.journal
logical_block_size_bytes = 4096
overlay_mode = disposable
"#;

    #[test]
    fn parses_multiple_clients_and_storage_modes() {
        let config = ServerConfig::parse(SAMPLE).expect("parse sample config");
        assert_eq!(config.target_name, "iqn.2026-01.local.rustdisk:lab");
        assert_eq!(config.port, 3260);
        assert_eq!(config.max_recv_data_segment_length, 65_536);
        assert_eq!(config.clients.len(), 2);
        assert_eq!(
            config.clients[0].initiator_name,
            "iqn.2026-01.local.rustdisk:pc01"
        );
        assert_eq!(config.clients[0].overlay_mode, OverlayMode::Persistent);
        assert_eq!(config.clients[1].logical_block_size_bytes, 4096);
        assert_eq!(config.clients[1].overlay_mode, OverlayMode::Disposable);
    }

    #[test]
    fn applies_safe_defaults() {
        let config = ServerConfig::parse(
            "[server]\ntarget_name = iqn.rustdisk:lab\n[client]\ninitiator_name = iqn.rustdisk:pc\nbase_image = base.img\noverlay = pc.overlay\njournal = pc.journal\n",
        )
        .expect("parse defaults");
        assert_eq!(config.port, 3260);
        assert_eq!(config.max_recv_data_segment_length, 256 * 1024);
        assert_eq!(config.authentication, AuthenticationMode::None);
        assert!(!config.require_mutual_chap);
        assert_eq!(config.clients[0].logical_block_size_bytes, 512);
        assert_eq!(config.clients[0].overlay_mode, OverlayMode::Persistent);
    }

    #[test]
    fn load_resolves_relative_storage_paths_against_config_directory() {
        use std::fs;
        use std::path::PathBuf;
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let directory =
            std::env::temp_dir().join(format!("rustdisk-config-load-{}-{id}", std::process::id()));
        fs::create_dir(&directory).expect("create config directory");
        let config_path = directory.join("server.conf");
        fs::write(
            &config_path,
            "[server]\ntarget_name = iqn.rustdisk:lab\n[client]\ninitiator_name = iqn.rustdisk:pc\nbase_image = images/base.img\noverlay = clients/pc.overlay\njournal = clients/pc.journal\n",
        )
        .expect("write config");

        let config = ServerConfig::load(&config_path).expect("load config");
        let base_directory = fs::canonicalize(&directory).expect("canonical config directory");
        assert_eq!(
            config.clients[0].base_image_path,
            base_directory.join(PathBuf::from("images/base.img"))
        );
        assert_eq!(
            config.clients[0].overlay_path,
            base_directory.join("clients/pc.overlay")
        );
        assert_eq!(
            config.clients[0].journal_path,
            base_directory.join("clients/pc.journal")
        );

        fs::remove_dir_all(directory).expect("remove config directory");
    }

    #[test]
    fn rejects_duplicate_keys() {
        assert!(matches!(
            ServerConfig::parse("[server]\ntarget_name = iqn.a\ntarget_name = iqn.b\n[client]\n"),
            Err(ConfigError { line: 3, .. })
        ));
    }

    #[test]
    fn rejects_settings_before_a_section() {
        assert!(matches!(
            ServerConfig::parse("target_name = iqn.a\n"),
            Err(ConfigError { line: 1, .. })
        ));
    }

    #[test]
    fn rejects_unknown_settings() {
        assert!(ServerConfig::parse(
            "[server]\ntarget_name=iqn.a\nunknown=value\n[client]\ninitiator_name=iqn.c\nbase_image=base\noverlay=o\njournal=j\n"
        )
        .is_err());
    }

    #[test]
    fn requires_a_client_mapping() {
        assert!(ServerConfig::parse("[server]\ntarget_name=iqn.a\n").is_err());
    }

    #[test]
    fn parses_chap_authentication_and_mutual_requirement() {
        let source = SAMPLE.replace(
            "max_recv_data_segment_length = 65536",
            "max_recv_data_segment_length = 65536\\nauthentication = chap\\nrequire_mutual_chap = yes",
        );
        let config = ServerConfig::parse(&source).expect("parse CHAP config");
        assert_eq!(config.authentication, AuthenticationMode::Chap);
        assert!(config.require_mutual_chap);
    }

    #[test]
    fn rejects_mutual_chap_when_authentication_is_disabled() {
        let source = SAMPLE.replace("port = 3260", "port = 3260\\nrequire_mutual_chap = yes");
        assert!(ServerConfig::parse(&source).is_err());
    }

    #[test]
    fn rejects_unknown_authentication_mode() {
        let source = SAMPLE.replace("port = 3260", "port = 3260\\nauthentication = password");
        assert!(ServerConfig::parse(&source).is_err());
    }

    #[test]
    fn rejects_invalid_mutual_chap_setting() {
        let source = SAMPLE.replace(
            "max_recv_data_segment_length = 65536",
            "max_recv_data_segment_length = 65536\\nauthentication = chap\\nrequire_mutual_chap = maybe",
        );
        assert!(ServerConfig::parse(&source).is_err());
    }

    #[test]
    fn rejects_invalid_segment_size() {
        assert!(ServerConfig::parse(
            "[server]\ntarget_name=iqn.a\nmax_recv_data_segment_length=128\n[client]\ninitiator_name=iqn.c\nbase_image=base\noverlay=o\njournal=j\n"
        )
        .is_err());
    }
}
