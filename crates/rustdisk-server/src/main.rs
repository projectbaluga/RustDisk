use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

use rustdisk_image::ReadOnlyRawImage;

const USAGE: &str = "RustDisk server

USAGE:
    rustdisk-server --help
    rustdisk-server --version
    rustdisk-server inspect-image <IMAGE_PATH> [LOGICAL_BLOCK_SIZE]

COMMANDS:
    inspect-image   Validate and display a raw disk image

OPTIONS:
    --help          Print this help
    --version       Print version

LOGICAL_BLOCK_SIZE defaults to 512 bytes. This command opens the image
read-only; it does not modify image contents or start network services.";

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Help,
    Version,
    InspectImage {
        path: PathBuf,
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
            let logical_block_size = match args.next() {
                Some(value) => value
                    .parse::<u32>()
                    .map_err(|_| "logical block size must be a positive integer".to_owned())?,
                None => 512,
            };
            if logical_block_size == 0 {
                return Err("logical block size must be greater than zero".to_owned());
            }
            if args.next().is_some() {
                return Err("too many arguments for inspect-image".to_owned());
            }
            Ok(Command::InspectImage {
                path: PathBuf::from(path),
                logical_block_size,
            })
        }
        other => Err(format!("unknown command: {other}")),
    }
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
