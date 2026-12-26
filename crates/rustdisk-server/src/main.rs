use std::env;
use std::fs::OpenOptions;
use std::path::PathBuf;
use std::process::ExitCode;

use rustdisk_image::ReadOnlyRawImage;

const USAGE: &str = "RustDisk server

USAGE:
    rustdisk-server --help
    rustdisk-server --version
    rustdisk-server inspect-image <IMAGE_PATH> [LOGICAL_BLOCK_SIZE]
    rustdisk-server create-image <IMAGE_PATH> <SIZE_BYTES> [LOGICAL_BLOCK_SIZE]

COMMANDS:
    inspect-image   Validate and display a raw disk image
    create-image    Create a new, zero-filled sparse raw disk image

OPTIONS:
    --help          Print this help
    --version       Print version

LOGICAL_BLOCK_SIZE defaults to 512 bytes. Image creation never overwrites an
existing path. Inspection opens images read-only; no network services start.";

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
    let mut file = OpenOptions::new()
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
        assert!(parse_args(args(&[
            "rustdisk-server",
            "create-image",
            "new.img",
            "0"
        ]))
        .is_err());
    }

    #[test]
    fn rejects_image_size_not_aligned_to_block_size() {
        assert!(parse_args(args(&[
            "rustdisk-server",
            "create-image",
            "new.img",
            "513",
            "512"
        ]))
        .is_err());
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
