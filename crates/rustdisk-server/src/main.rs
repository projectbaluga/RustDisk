use std::env;
use std::fs::OpenOptions;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use rustdisk_image::ReadOnlyRawImage;
use rustdisk_image::cow::{CowDisk, OverlayMode};
use rustdisk_server::chap::ChapSecret;
use rustdisk_server::chap_vault::{ChapVaultError, WindowsChapCredentialVault};
use rustdisk_server::iscsi_tcp::LoopbackIscsiListener;
use rustdisk_server::login::LoginPolicy;
use rustdisk_server::scsi::ScsiTarget;
use rustdisk_server::server_config::{AuthenticationMode, ServerConfig};
use rustdisk_server::tftp::TftpServer;

const USAGE: &str = "RustDisk server

USAGE:
    rustdisk-server --help
    rustdisk-server --version
    rustdisk-server inspect-image <IMAGE_PATH> [LOGICAL_BLOCK_SIZE]
    rustdisk-server create-image <IMAGE_PATH> <SIZE_BYTES> [LOGICAL_BLOCK_SIZE]
    rustdisk-server serve-tftp <BIND_IP:PORT> <ASSET_ROOT> [MAX_FILE_SIZE_BYTES]
    rustdisk-server validate-config <CONFIG_PATH>
    rustdisk-server serve-loopback-config <CONFIG_PATH>
    rustdisk-server chap-provision-initiator <TARGET_IQN> <INITIATOR_IQN>
    rustdisk-server chap-provision-target <TARGET_IQN>

COMMANDS:
    inspect-image   Validate and display a raw disk image
    create-image    Create a new, zero-filled sparse raw disk image
    serve-tftp      Serve read-only boot assets on an explicit IPv4 address
    validate-config Check config, storage, and protected credentials
    serve-loopback-config  Serve configured clients on 127.0.0.1
    chap-provision-initiator Generate and store a per-initiator CHAP secret
    chap-provision-target Generate and store the target mutual-CHAP secret

OPTIONS:
    --help          Print this help
    --version       Print version

LOGICAL_BLOCK_SIZE defaults to 512 bytes. Image creation never overwrites an
existing path. serve-loopback remains an unauthenticated development mode. serve-loopback-config
supports AuthMethod=None or Windows Credential Manager-backed CHAP; both bind
to 127.0.0.1 only and are not suitable for LAN use. The configured service
accepts up to 32 concurrent sessions. TFTP serves read-only files from a confined asset root, requires an explicit local IPv4 bind address, and must be used only on a controlled network. See docs/server-config.md and docs/TFTP.md for details.";

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Help,
    Version,
    InspectImage {
        path: PathBuf,
        logical_block_size: u32,
    },
    CreateImage {
        path: PathBuf,
        size_bytes: u64,
        logical_block_size: u32,
    },
    ServeLoopback {
        base_path: PathBuf,
        overlay_path: PathBuf,
        journal_path: PathBuf,
        target_name: String,
        port: u16,
        logical_block_size: u32,
    },
    ServeTftp {
        bind_address: SocketAddr,
        asset_root: PathBuf,
        max_file_size_bytes: u64,
    },
    ValidateConfig {
        path: PathBuf,
    },
    ServeLoopbackConfig {
        path: PathBuf,
    },
    ChapProvisionInitiator {
        target_name: String,
        initiator_name: String,
    },
    ChapProvisionTarget {
        target_name: String,
    },
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Command, String> {
    let mut args = args.into_iter();
    let _program = args.next();
    let Some(command) = args.next() else {
        return Ok(Command::Help);
    };

    match command.as_str() {
        "--help" | "-h" => {
            if args.next().is_some() {
                return Err("unexpected argument after --help".to_owned());
            }
            Ok(Command::Help)
        }
        "--version" | "-V" => {
            if args.next().is_some() {
                return Err("unexpected argument after --version".to_owned());
            }
            Ok(Command::Version)
        }
        "inspect-image" => {
            let path = args
                .next()
                .ok_or_else(|| "inspect-image requires an image path".to_owned())?;
            let logical_block_size = parse_block_size(args.next())?;
            if args.next().is_some() {
                return Err("too many arguments for inspect-image".to_owned());
            }
            Ok(Command::InspectImage {
                path: PathBuf::from(path),
                logical_block_size,
            })
        }
        "create-image" => {
            let path = args
                .next()
                .ok_or_else(|| "create-image requires an image path".to_owned())?;
            let size_bytes = args
                .next()
                .ok_or_else(|| "create-image requires a size in bytes".to_owned())?
                .parse::<u64>()
                .map_err(|_| "image size must be a positive integer".to_owned())?;
            if size_bytes == 0 {
                return Err("image size must be greater than zero".to_owned());
            }
            let logical_block_size = parse_block_size(args.next())?;
            if size_bytes % u64::from(logical_block_size) != 0 {
                return Err("image size must be aligned to the logical block size".to_owned());
            }
            if args.next().is_some() {
                return Err("too many arguments for create-image".to_owned());
            }
            Ok(Command::CreateImage {
                path: PathBuf::from(path),
                size_bytes,
                logical_block_size,
            })
        }
        "serve-tftp" => {
            let bind_address = args
                .next()
                .ok_or_else(|| "serve-tftp requires an explicit BIND_IP:PORT".to_owned())?
                .parse::<SocketAddr>()
                .map_err(|_| "BIND_IP:PORT must be a valid socket address".to_owned())?;
            let asset_root = args
                .next()
                .ok_or_else(|| "serve-tftp requires an asset root directory".to_owned())?;
            let max_file_size_bytes = args
                .next()
                .map(|value| value.parse::<u64>())
                .transpose()
                .map_err(|_| "maximum file size must be a positive integer".to_owned())?
                .unwrap_or(512 * 1024 * 1024);
            if max_file_size_bytes == 0 {
                return Err("maximum file size must be greater than zero".to_owned());
            }
            if args.next().is_some() {
                return Err("too many arguments for serve-tftp".to_owned());
            }
            Ok(Command::ServeTftp {
                bind_address,
                asset_root: PathBuf::from(asset_root),
                max_file_size_bytes,
            })
        }
        "validate-config" => {
            let path = args
                .next()
                .ok_or_else(|| "validate-config requires a config file path".to_owned())?;
            if args.next().is_some() {
                return Err("too many arguments for validate-config".to_owned());
            }
            Ok(Command::ValidateConfig {
                path: PathBuf::from(path),
            })
        }
        "serve-loopback-config" => {
            let path = args
                .next()
                .ok_or_else(|| "serve-loopback-config requires a config file path".to_owned())?;
            if args.next().is_some() {
                return Err("too many arguments for serve-loopback-config".to_owned());
            }
            Ok(Command::ServeLoopbackConfig {
                path: PathBuf::from(path),
            })
        }
        "chap-provision-initiator" => {
            let target_name = args
                .next()
                .ok_or_else(|| "chap-provision-initiator requires a target IQN".to_owned())?;
            let initiator_name = args
                .next()
                .ok_or_else(|| "chap-provision-initiator requires an initiator IQN".to_owned())?;
            if args.next().is_some() {
                return Err("too many arguments for chap-provision-initiator".to_owned());
            }
            Ok(Command::ChapProvisionInitiator {
                target_name,
                initiator_name,
            })
        }
        "chap-provision-target" => {
            let target_name = args
                .next()
                .ok_or_else(|| "chap-provision-target requires a target IQN".to_owned())?;
            if args.next().is_some() {
                return Err("too many arguments for chap-provision-target".to_owned());
            }
            Ok(Command::ChapProvisionTarget { target_name })
        }
        "serve-loopback" => {
            let base_path = args
                .next()
                .ok_or_else(|| "serve-loopback requires a base image path".to_owned())?;
            let overlay_path = args
                .next()
                .ok_or_else(|| "serve-loopback requires an overlay path".to_owned())?;
            let journal_path = args
                .next()
                .ok_or_else(|| "serve-loopback requires a journal path".to_owned())?;
            let target_name = args
                .next()
                .ok_or_else(|| "serve-loopback requires a target IQN".to_owned())?;
            let port = args
                .next()
                .map(|value| value.parse::<u16>())
                .transpose()
                .map_err(|_| "port must be an integer from 0 to 65535".to_owned())?
                .unwrap_or(3260);
            let logical_block_size = parse_block_size(args.next())?;
            if args.next().is_some() {
                return Err("too many arguments for serve-loopback".to_owned());
            }
            Ok(Command::ServeLoopback {
                base_path: PathBuf::from(base_path),
                overlay_path: PathBuf::from(overlay_path),
                journal_path: PathBuf::from(journal_path),
                target_name,
                port,
                logical_block_size,
            })
        }
        other => Err(format!("unknown command: {other}")),
    }
}

fn parse_block_size(value: Option<String>) -> Result<u32, String> {
    let logical_block_size = match value {
        Some(value) => value
            .parse::<u32>()
            .map_err(|_| "logical block size must be a positive integer".to_owned())?,
        None => 512,
    };
    if logical_block_size == 0 {
        return Err("logical block size must be greater than zero".to_owned());
    }
    Ok(logical_block_size)
}

fn create_image(path: &std::path::Path, size_bytes: u64) -> Result<(), String> {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| format!("could not create {}: {error}", path.display()))?;

    let result = file
        .set_len(size_bytes)
        .and_then(|()| file.sync_all())
        .map_err(|error| format!("could not initialize {}: {error}", path.display()));
    drop(file);

    if let Err(error) = result {
        let _ = std::fs::remove_file(path);
        return Err(error);
    }

    Ok(())
}

fn validate_server_config(config: &ServerConfig) -> Result<(), String> {
    config
        .client_registry()
        .map_err(|error| format!("invalid client registry: {error}"))?;

    for client in &config.clients {
        let image =
            ReadOnlyRawImage::open(&client.base_image_path, client.logical_block_size_bytes)
                .map_err(|error| {
                    format!(
                        "invalid base image for {} at {}: {error}",
                        client.initiator_name,
                        client.base_image_path.display()
                    )
                })?;
        let geometry = image.geometry();

        if client.overlay_mode == OverlayMode::Disposable
            && (client.overlay_path.exists() || client.journal_path.exists())
        {
            return Err(format!(
                "disposable overlay for {} already exists; inspect and remove stale files before starting",
                client.initiator_name
            ));
        }

        if client.overlay_path.exists() {
            let metadata = std::fs::metadata(&client.overlay_path).map_err(|error| {
                format!(
                    "could not inspect overlay {}: {error}",
                    client.overlay_path.display()
                )
            })?;
            if !metadata.is_file() || metadata.len() != geometry.capacity_bytes() {
                return Err(format!(
                    "overlay {} must be a regular file with capacity {} bytes",
                    client.overlay_path.display(),
                    geometry.capacity_bytes()
                ));
            }
        }

        let journal_path = &client.journal_path;
        if journal_path.exists() {
            let metadata = std::fs::metadata(journal_path).map_err(|error| {
                format!(
                    "could not inspect journal {}: {error}",
                    journal_path.display()
                )
            })?;
            if !metadata.is_file() {
                return Err(format!(
                    "journal {} must be a regular file",
                    journal_path.display()
                ));
            }
        }
    }

    Ok(())
}

fn load_configured_chap_authentication(
    config: &ServerConfig,
) -> Result<Option<rustdisk_server::chap::ChapAuthConfig>, String> {
    if config.authentication == AuthenticationMode::None {
        return Ok(None);
    }

    let initiator_names = config
        .clients
        .iter()
        .map(|client| client.initiator_name.as_str())
        .collect::<Vec<_>>();
    WindowsChapCredentialVault::new()
        .load_auth_config(
            &config.target_name,
            &initiator_names,
            config.require_mutual_chap,
        )
        .map(Some)
        .map_err(|error| match error {
            ChapVaultError::UnsupportedPlatform => {
                "CHAP mode requires Windows Credential Manager on the service host".to_owned()
            }
            ChapVaultError::CredentialNotFound => {
                "CHAP credentials are missing; provision every configured initiator in Windows Credential Manager".to_owned()
            }
            other => format!("could not load protected CHAP credentials: {other}"),
        })
}

fn run(command: Command) -> Result<(), String> {
    match command {
        Command::Help => {
            println!("{USAGE}");
            Ok(())
        }
        Command::Version => {
            println!("{} {}", rustdisk_core::PRODUCT_NAME, rustdisk_core::VERSION);
            Ok(())
        }
        Command::InspectImage {
            path,
            logical_block_size,
        } => {
            let image = ReadOnlyRawImage::open(&path, logical_block_size)
                .map_err(|error| format!("could not inspect {}: {error}", path.display()))?;
            let geometry = image.geometry();
            println!("Image: {}", path.display());
            println!("Access: read-only");
            println!("Capacity: {} bytes", geometry.capacity_bytes());
            println!(
                "Logical block size: {} bytes",
                geometry.logical_block_size_bytes()
            );
            println!("Logical blocks: {}", geometry.capacity_blocks());
            Ok(())
        }
        Command::CreateImage {
            path,
            size_bytes,
            logical_block_size,
        } => {
            create_image(&path, size_bytes)?;
            println!("Created image: {}", path.display());
            println!("Capacity: {size_bytes} bytes");
            println!("Logical block size: {logical_block_size} bytes");
            println!("Existing files are never overwritten.");
            Ok(())
        }
        Command::ServeTftp {
            bind_address,
            asset_root,
            max_file_size_bytes,
        } => {
            let server = TftpServer::bind(bind_address, &asset_root, max_file_size_bytes)
                .map_err(|error| format!("could not start RustDisk TFTP service: {error}"))?;
            let address = server
                .local_addr()
                .map_err(|error| format!("could not inspect TFTP listener address: {error}"))?;
            println!("RustDisk read-only TFTP service listening on {address}");
            println!("Asset root: {}", asset_root.display());
            println!("Maximum file size: {max_file_size_bytes} bytes");
            println!("Maximum concurrent transfers: 32");
            println!(
                "Access: unauthenticated, read-only; publish only non-secret boot assets on a controlled network."
            );
            server
                .serve_forever()
                .map_err(|error| format!("RustDisk TFTP service failed: {error}"))
        }
        Command::ValidateConfig { path } => {
            let config = ServerConfig::load(&path)
                .map_err(|error| format!("could not load {}: {error}", path.display()))?;
            validate_server_config(&config)?;

            println!("Target: {}", config.target_name);
            println!("Listen address: 127.0.0.1:{}", config.port);
            println!("Configured clients: {}", config.clients.len());
            for client in &config.clients {
                println!("Client: {}", client.initiator_name);
                println!("  Base image: {}", client.base_image_path.display());
                println!(
                    "  Logical block size: {} bytes",
                    client.logical_block_size_bytes
                );
                println!("  Overlay: {}", client.overlay_path.display());
                println!("  Journal: {}", client.journal_path.display());
                println!("  Mode: {:?}", client.overlay_mode);
            }
            let chap_authentication = load_configured_chap_authentication(&config)?;
            println!("Authentication: {:?}", config.authentication);
            if config.require_mutual_chap {
                println!("Mutual CHAP: required");
            }
            if chap_authentication.is_some() {
                println!("Protected CHAP credentials: available for all configured clients");
            }
            println!(
                "Configuration, base images, protected credentials, and existing overlay sizes are valid."
            );
            println!("Journal replay and overlay recovery are checked when each client connects.");
            println!("The service remains loopback-only.");
            Ok(())
        }
        Command::ChapProvisionInitiator {
            target_name,
            initiator_name,
        } => {
            let secret = ChapSecret::generate()
                .map_err(|error| format!("could not generate CHAP secret: {error}"))?;
            WindowsChapCredentialVault::new()
                .store_initiator_secret(&target_name, &initiator_name, &secret)
                .map_err(|error| format!("could not store initiator credential: {error}"))?;
            println!(
                "Stored the initiator CHAP credential in this Windows user's Credential Manager."
            );
            println!("Target: {target_name}");
            println!("Initiator: {initiator_name}");
            println!(
                "One-time CHAP secret (128-bit, shown once): {}",
                secret.expose_once()
            );
            println!(
                "Enter this value in the initiator's CHAP secret field using a secure local session."
            );
            println!(
                "Run the RustDisk service under the same Windows account that owns this credential."
            );
            Ok(())
        }
        Command::ChapProvisionTarget { target_name } => {
            let secret = ChapSecret::generate()
                .map_err(|error| format!("could not generate target CHAP secret: {error}"))?;
            WindowsChapCredentialVault::new()
                .store_target_secret(&target_name, &secret)
                .map_err(|error| format!("could not store target credential: {error}"))?;
            println!(
                "Stored the mutual-CHAP target credential in this Windows user's Credential Manager."
            );
            println!("Target: {target_name}");
            println!(
                "One-time target secret (128-bit, shown once): {}",
                secret.expose_once()
            );
            println!("Provision this value as the initiator's target-authentication secret.");
            println!(
                "Run the RustDisk service under the same Windows account that owns this credential."
            );
            Ok(())
        }
        Command::ServeLoopbackConfig { path } => {
            let config = ServerConfig::load(&path)
                .map_err(|error| format!("could not load {}: {error}", path.display()))?;
            let chap_authentication = load_configured_chap_authentication(&config)?;
            let registry = Arc::new(
                config
                    .client_registry()
                    .map_err(|error| format!("invalid client registry: {error}"))?,
            );
            let listener = LoopbackIscsiListener::bind(config.port)
                .map_err(|error| format!("could not bind loopback iSCSI listener: {error}"))?;
            let address = listener
                .local_addr()
                .map_err(|error| format!("could not inspect listener address: {error}"))?;
            println!("RustDisk multi-client iSCSI service listening on {address}");
            println!("Target: {}", config.target_name);
            println!("Configured clients: {}", registry.len());
            println!("Concurrent session limit: 32");

            let policy = LoginPolicy {
                target_name: config.target_name,
                max_recv_data_segment_length: config.max_recv_data_segment_length,
                allow_unauthenticated_loopback: chap_authentication.is_none(),
            };
            match chap_authentication {
                Some(authentication) => {
                    println!("Access: CHAP-authenticated loopback only; not suitable for LAN use.");
                    listener
                        .serve_forever_with_chap_registry(policy, authentication, registry)
                        .map_err(|error| format!("CHAP iSCSI service failed: {error}"))
                }
                None => {
                    println!("Access: unauthenticated loopback only; not suitable for LAN use.");
                    listener
                        .serve_forever_with_registry(policy, registry)
                        .map_err(|error| format!("iSCSI service failed: {error}"))
                }
            }
        }
        Command::ServeLoopback {
            base_path,
            overlay_path,
            journal_path,
            target_name,
            port,
            logical_block_size,
        } => {
            let disk = CowDisk::open(
                &base_path,
                &overlay_path,
                &journal_path,
                logical_block_size,
                OverlayMode::Persistent,
            )
            .map_err(|error| format!("could not open client overlay: {error}"))?;
            let target = ScsiTarget::new(disk);
            let listener = LoopbackIscsiListener::bind(port)
                .map_err(|error| format!("could not bind loopback iSCSI listener: {error}"))?;
            let address = listener
                .local_addr()
                .map_err(|error| format!("could not inspect listener address: {error}"))?;
            println!("RustDisk iSCSI target listening on {address}");
            println!("Target: {target_name}");
            println!("Access: unauthenticated loopback only; one session");
            println!("This development mode is not suitable for LAN exposure.");
            listener
                .serve_next(
                    target,
                    LoginPolicy {
                        target_name,
                        max_recv_data_segment_length: 256 * 1024,
                        allow_unauthenticated_loopback: true,
                    },
                )
                .map_err(|error| format!("iSCSI session failed: {error}"))?;
            println!("iSCSI session closed.");
            Ok(())
        }
    }
}

fn main() -> ExitCode {
    match parse_args(env::args()).and_then(run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            eprintln!("Run 'rustdisk-server --help' for usage.");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, parse_args};
    use std::path::PathBuf;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn defaults_to_help_without_arguments() {
        assert_eq!(parse_args(args(&["rustdisk-server"])), Ok(Command::Help));
    }

    #[test]
    fn parses_read_only_image_inspection() {
        assert_eq!(
            parse_args(args(&["rustdisk-server", "inspect-image", "disk.img"])),
            Ok(Command::InspectImage {
                path: PathBuf::from("disk.img"),
                logical_block_size: 512,
            })
        );
    }

    #[test]
    fn accepts_an_explicit_logical_block_size() {
        assert_eq!(
            parse_args(args(&[
                "rustdisk-server",
                "inspect-image",
                "disk.img",
                "4096"
            ])),
            Ok(Command::InspectImage {
                path: PathBuf::from("disk.img"),
                logical_block_size: 4096,
            })
        );
    }

    #[test]
    fn parses_new_image_creation() {
        assert_eq!(
            parse_args(args(&[
                "rustdisk-server",
                "create-image",
                "new.img",
                "1048576",
                "4096"
            ])),
            Ok(Command::CreateImage {
                path: PathBuf::from("new.img"),
                size_bytes: 1_048_576,
                logical_block_size: 4096,
            })
        );
    }

    fn config_for_validation(root: &std::path::Path, mode: &str) -> super::ServerConfig {
        use std::fs;

        let config_path = root.join("server.conf");
        fs::write(
            &config_path,
            format!(
                "[server]\ntarget_name = iqn.rustdisk:lab\n[client]\ninitiator_name = iqn.rustdisk:pc01\nbase_image = base.img\noverlay = client.overlay\njournal = client.journal\nlogical_block_size_bytes = 512\noverlay_mode = {mode}\n"
            ),
        )
        .expect("write validation config");
        super::ServerConfig::load(config_path).expect("load validation config")
    }

    #[test]
    fn validates_a_base_image_with_a_new_persistent_overlay() {
        use super::{create_image, validate_server_config};
        use std::fs;

        let root =
            std::env::temp_dir().join(format!("rustdisk-validate-config-{}", std::process::id()));
        fs::create_dir(&root).expect("create validation directory");
        create_image(&root.join("base.img"), 4096).expect("create base image");

        let config = config_for_validation(&root, "persistent");
        validate_server_config(&config).expect("valid configuration");

        fs::remove_dir_all(root).expect("remove validation directory");
    }

    #[test]
    fn rejects_a_persistent_overlay_with_the_wrong_capacity() {
        use super::{create_image, validate_server_config};
        use std::fs;

        let root =
            std::env::temp_dir().join(format!("rustdisk-validate-size-{}", std::process::id()));
        fs::create_dir(&root).expect("create validation directory");
        create_image(&root.join("base.img"), 4096).expect("create base image");
        create_image(&root.join("client.overlay"), 512).expect("create undersized overlay");

        let config = config_for_validation(&root, "persistent");
        assert!(
            validate_server_config(&config)
                .expect_err("reject undersized overlay")
                .contains("capacity 4096 bytes")
        );

        fs::remove_dir_all(root).expect("remove validation directory");
    }

    #[test]
    fn rejects_stale_disposable_overlay_files() {
        use super::{create_image, validate_server_config};
        use std::fs;

        let root = std::env::temp_dir().join(format!(
            "rustdisk-validate-disposable-{}",
            std::process::id()
        ));
        fs::create_dir(&root).expect("create validation directory");
        create_image(&root.join("base.img"), 4096).expect("create base image");
        create_image(&root.join("client.overlay"), 4096).expect("create stale overlay");

        let config = config_for_validation(&root, "disposable");
        assert!(
            validate_server_config(&config)
                .expect_err("reject stale disposable overlay")
                .contains("already exists")
        );

        fs::remove_dir_all(root).expect("remove validation directory");
    }

    #[test]
    fn parses_tftp_service_with_explicit_ipv4_bind_and_default_limit() {
        assert_eq!(
            parse_args(args(&[
                "rustdisk-server",
                "serve-tftp",
                "192.168.10.2:69",
                "boot-assets"
            ])),
            Ok(Command::ServeTftp {
                bind_address: "192.168.10.2:69".parse().expect("valid address"),
                asset_root: PathBuf::from("boot-assets"),
                max_file_size_bytes: 512 * 1024 * 1024,
            })
        );
    }

    #[test]
    fn parses_tftp_service_with_custom_limit_and_rejects_invalid_arguments() {
        assert_eq!(
            parse_args(args(&[
                "rustdisk-server",
                "serve-tftp",
                "127.0.0.1:6969",
                "boot",
                "1048576"
            ])),
            Ok(Command::ServeTftp {
                bind_address: "127.0.0.1:6969".parse().expect("valid address"),
                asset_root: PathBuf::from("boot"),
                max_file_size_bytes: 1_048_576,
            })
        );
        assert!(
            parse_args(args(&[
                "rustdisk-server",
                "serve-tftp",
                "0.0.0.0:69",
                "boot",
                "0"
            ]))
            .is_err()
        );
        assert!(parse_args(args(&["rustdisk-server", "serve-tftp", "127.0.0.1:69"])).is_err());
    }

    #[test]
    fn parses_validate_config_command() {
        assert_eq!(
            parse_args(args(&[
                "rustdisk-server",
                "validate-config",
                "rustdisk-server.conf"
            ])),
            Ok(Command::ValidateConfig {
                path: PathBuf::from("rustdisk-server.conf"),
            })
        );
    }

    #[test]
    fn parses_chap_initiator_provisioning_command() {
        assert_eq!(
            parse_args(args(&[
                "rustdisk-server",
                "chap-provision-initiator",
                "iqn.rustdisk:target0",
                "iqn.rustdisk:pc01"
            ])),
            Ok(Command::ChapProvisionInitiator {
                target_name: "iqn.rustdisk:target0".to_owned(),
                initiator_name: "iqn.rustdisk:pc01".to_owned(),
            })
        );
    }

    #[test]
    fn parses_chap_target_provisioning_command() {
        assert_eq!(
            parse_args(args(&[
                "rustdisk-server",
                "chap-provision-target",
                "iqn.rustdisk:target0"
            ])),
            Ok(Command::ChapProvisionTarget {
                target_name: "iqn.rustdisk:target0".to_owned(),
            })
        );
    }

    #[test]
    fn rejects_chap_provisioning_with_missing_or_extra_arguments() {
        assert!(parse_args(args(&["rustdisk-server", "chap-provision-initiator"])).is_err());
        assert!(
            parse_args(args(&[
                "rustdisk-server",
                "chap-provision-initiator",
                "iqn.rustdisk:target0"
            ]))
            .is_err()
        );
        assert!(
            parse_args(args(&[
                "rustdisk-server",
                "chap-provision-target",
                "iqn.rustdisk:target0",
                "extra"
            ]))
            .is_err()
        );
    }

    #[test]
    fn parses_multi_client_config_command() {
        assert_eq!(
            parse_args(args(&[
                "rustdisk-server",
                "serve-loopback-config",
                "rustdisk-server.conf"
            ])),
            Ok(Command::ServeLoopbackConfig {
                path: PathBuf::from("rustdisk-server.conf"),
            })
        );
    }

    #[test]
    fn parses_loopback_target_command() {
        assert_eq!(
            parse_args(args(&[
                "rustdisk-server",
                "serve-loopback",
                "base.img",
                "client.overlay",
                "client.journal",
                "iqn.2026-01.local.rustdisk:client0",
                "3260",
                "4096",
            ])),
            Ok(Command::ServeLoopback {
                base_path: PathBuf::from("base.img"),
                overlay_path: PathBuf::from("client.overlay"),
                journal_path: PathBuf::from("client.journal"),
                target_name: "iqn.2026-01.local.rustdisk:client0".to_owned(),
                port: 3260,
                logical_block_size: 4096,
            })
        );
    }

    #[test]
    fn creates_zero_filled_image_without_overwriting_existing_files() {
        use super::create_image;
        use std::fs;
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rustdisk-create-image-{}-{id}.img",
            std::process::id()
        ));

        create_image(&path, 4096).expect("create image");
        assert_eq!(fs::metadata(&path).expect("image metadata").len(), 4096);
        assert_eq!(fs::read(&path).expect("read sparse image"), vec![0; 4096]);

        let overwrite = create_image(&path, 8192);
        assert!(overwrite.is_err());
        assert_eq!(fs::metadata(&path).expect("preserved metadata").len(), 4096);

        fs::remove_file(path).expect("remove image");
    }

    #[test]
    fn rejects_zero_image_size() {
        assert!(parse_args(args(&["rustdisk-server", "create-image", "new.img", "0"])).is_err());
    }

    #[test]
    fn rejects_image_size_not_aligned_to_block_size() {
        assert!(
            parse_args(args(&[
                "rustdisk-server",
                "create-image",
                "new.img",
                "513",
                "512"
            ]))
            .is_err()
        );
    }

    #[test]
    fn rejects_zero_block_size() {
        assert!(parse_args(args(&["rustdisk-server", "inspect-image", "disk.img", "0"])).is_err());
    }

    #[test]
    fn rejects_extra_arguments() {
        assert!(
            parse_args(args(&[
                "rustdisk-server",
                "inspect-image",
                "disk.img",
                "512",
                "extra"
            ]))
            .is_err()
        );
    }
}
