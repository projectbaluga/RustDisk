//! Minimal SCSI command processing for a single RustDisk logical unit.
//!
//! This module implements the command semantics needed by an initial block
//! target prototype. It is not an iSCSI transport or a complete SCSI device.

use rustdisk_core::block::BlockRange;
use rustdisk_image::cow::{CowDisk, CowDiskError};

/// Maximum single-command data transfer accepted by the initial target.
pub const MAX_SCSI_TRANSFER_BYTES: usize = 16 * 1024 * 1024;

/// SCSI status returned for one command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScsiStatus {
    /// Command completed successfully.
    Good,
    /// Command failed and includes sense data.
    CheckCondition,
}

/// Fixed-format sense information for a failed command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScsiSense {
    /// Sense key.
    pub key: u8,
    /// Additional sense code.
    pub asc: u8,
    /// Additional sense code qualifier.
    pub ascq: u8,
}

/// Result of executing one SCSI command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScsiResponse {
    /// SCSI status byte semantics.
    pub status: ScsiStatus,
    /// Data returned by the target for successful data-in commands.
    pub data: Vec<u8>,
    /// Sense data when status is CheckCondition.
    pub sense: Option<ScsiSense>,
}

impl ScsiResponse {
    fn good(data: Vec<u8>) -> Self {
        Self {
            status: ScsiStatus::Good,
            data,
            sense: None,
        }
    }

    fn check_condition(key: u8, asc: u8, ascq: u8) -> Self {
        Self {
            status: ScsiStatus::CheckCondition,
            data: Vec::new(),
            sense: Some(ScsiSense { key, asc, ascq }),
        }
    }
}

/// SCSI command processor backed by one client's copy-on-write disk.
pub struct ScsiTarget {
    disk: CowDisk,
    last_sense: Option<ScsiSense>,
}

impl ScsiTarget {
    /// Creates a target around an already-open client disk.
    #[must_use]
    pub const fn new(disk: CowDisk) -> Self {
        Self {
            disk,
            last_sense: None,
        }
    }

    /// Returns the number of logical blocks exposed by this target.
    #[must_use]
    pub const fn capacity_blocks(&self) -> u64 {
        self.disk.capacity_blocks()
    }

    /// Executes a SCSI CDB and optional data-out payload.
    ///
    /// Supported commands: TEST UNIT READY, INQUIRY (standard page), REQUEST
    /// SENSE, READ CAPACITY(10/16), READ(10/16), WRITE(10/16), and
    /// SYNCHRONIZE CACHE(10/16). Unsupported commands return CHECK CONDITION.
    pub fn execute(&mut self, cdb: &[u8], data_out: &[u8]) -> ScsiResponse {
        let Some(&opcode) = cdb.first() else {
            let response = ScsiResponse::check_condition(0x05, 0x24, 0x00);
            self.last_sense = response.sense;
            return response;
        };

        if opcode == 0x03 {
            return self.request_sense(cdb);
        }

        let response = match opcode {
            0x00 => {
                if cdb.len() < 6 {
                    ScsiResponse::check_condition(0x05, 0x24, 0x00)
                } else {
                    ScsiResponse::good(Vec::new())
                }
            }
            0x12 => self.inquiry(cdb),
            0x25 => self.read_capacity_10(cdb),
            0x9E => self.read_capacity_16(cdb),
            0x28 => self.read_10(cdb),
            0x88 => self.read_16(cdb),
            0x2A => self.write_10(cdb, data_out),
            0x8A => self.write_16(cdb, data_out),
            0x35 | 0x91 => {
                let required_length = if opcode == 0x35 { 10 } else { 16 };
                if cdb.len() < required_length {
                    ScsiResponse::check_condition(0x05, 0x24, 0x00)
                } else {
                    // Every accepted overlay block write is journal-committed
                    // and synced before its WRITE command returns.
                    ScsiResponse::good(Vec::new())
                }
            }
            _ => ScsiResponse::check_condition(0x05, 0x20, 0x00),
        };

        if response.status == ScsiStatus::CheckCondition {
            self.last_sense = response.sense;
        }
        response
    }

    fn request_sense(&mut self, cdb: &[u8]) -> ScsiResponse {
        if cdb.len() < 6 {
            return ScsiResponse::check_condition(0x05, 0x24, 0x00);
        }

        let sense = self.last_sense.take().unwrap_or(ScsiSense {
            key: 0x00,
            asc: 0x00,
            ascq: 0x00,
        });
        let mut data = vec![0_u8; 18];
        data[0] = 0x70;
        data[2] = sense.key;
        data[7] = 10;
        data[12] = sense.asc;
        data[13] = sense.ascq;
        data.truncate(usize::from(cdb[4]).min(data.len()));
        ScsiResponse::good(data)
    }

    fn inquiry(&self, cdb: &[u8]) -> ScsiResponse {
        if cdb.len() < 6 || cdb[1] & 0x01 != 0 || cdb[2] != 0 {
            return ScsiResponse::check_condition(0x05, 0x24, 0x00);
        }

        let mut data = vec![0_u8; 36];
        data[0] = 0x00; // Direct-access block device.
        data[2] = 0x06; // SPC-4 compatible response data.
        data[3] = 0x02; // Response data format.
        data[4] = 31; // Additional length.
        data[7] = 0x02; // Command queueing capability.
        data[8..16].copy_from_slice(b"RUSTDISK");
        data[16..32].copy_from_slice(b"VIRTUAL DISK    ");
        data[32..36].copy_from_slice(b"0001");

        let allocation_length = usize::from(cdb[4]);
        data.truncate(allocation_length.min(data.len()));
        ScsiResponse::good(data)
    }

    fn read_capacity_10(&self, cdb: &[u8]) -> ScsiResponse {
        if cdb.len() < 10 {
            return ScsiResponse::check_condition(0x05, 0x24, 0x00);
        }

        let last_lba = self.disk.capacity_blocks().saturating_sub(1);
        let last_lba = u32::try_from(last_lba).unwrap_or(u32::MAX);
        let block_size = self.disk.logical_block_size_bytes();
        let mut data = Vec::with_capacity(8);
        data.extend_from_slice(&last_lba.to_be_bytes());
        data.extend_from_slice(&block_size.to_be_bytes());
        ScsiResponse::good(data)
    }

    fn read_capacity_16(&self, cdb: &[u8]) -> ScsiResponse {
        if cdb.len() < 16 || cdb[1] & 0x1F != 0x10 {
            return ScsiResponse::check_condition(0x05, 0x24, 0x00);
        }

        let last_lba = self.disk.capacity_blocks().saturating_sub(1);
        let block_size = self.disk.logical_block_size_bytes();
        let mut data = vec![0_u8; 32];
        data[0..8].copy_from_slice(&last_lba.to_be_bytes());
        data[8..12].copy_from_slice(&block_size.to_be_bytes());
        let allocation_length = u32::from_be_bytes([cdb[10], cdb[11], cdb[12], cdb[13]]) as usize;
        data.truncate(allocation_length.min(data.len()));
        ScsiResponse::good(data)
    }

    fn read_16(&self, cdb: &[u8]) -> ScsiResponse {
        if cdb.len() < 16 {
            return ScsiResponse::check_condition(0x05, 0x24, 0x00);
        }
        let lba = u64::from_be_bytes(cdb[2..10].try_into().expect("fixed-width LBA"));
        let blocks = u64::from(u32::from_be_bytes(
            cdb[10..14].try_into().expect("fixed-width transfer length"),
        ));
        self.read_blocks(lba, blocks)
    }

    fn read_blocks(&self, lba: u64, blocks: u64) -> ScsiResponse {
        if blocks == 0 {
            return ScsiResponse::good(Vec::new());
        }
        let Some(length) = transfer_length(blocks, self.disk.logical_block_size_bytes()) else {
            return ScsiResponse::check_condition(0x05, 0x24, 0x00);
        };
        let mut data = vec![0_u8; length];
        match self
            .disk
            .read_blocks(BlockRange::new(lba, blocks), &mut data)
        {
            Ok(()) => ScsiResponse::good(data),
            Err(error) => storage_error(error),
        }
    }

    fn read_10(&self, cdb: &[u8]) -> ScsiResponse {
        if cdb.len() < 10 {
            return ScsiResponse::check_condition(0x05, 0x24, 0x00);
        }

        let lba = u64::from(u32::from_be_bytes([cdb[2], cdb[3], cdb[4], cdb[5]]));
        let blocks = u64::from(u16::from_be_bytes([cdb[7], cdb[8]]));
        self.read_blocks(lba, blocks)
    }

    fn write_16(&mut self, cdb: &[u8], data_out: &[u8]) -> ScsiResponse {
        if cdb.len() < 16 {
            return ScsiResponse::check_condition(0x05, 0x24, 0x00);
        }
        let lba = u64::from_be_bytes(cdb[2..10].try_into().expect("fixed-width LBA"));
        let blocks = u64::from(u32::from_be_bytes(
            cdb[10..14].try_into().expect("fixed-width transfer length"),
        ));
        self.write_blocks(lba, blocks, data_out)
    }

    fn write_10(&mut self, cdb: &[u8], data_out: &[u8]) -> ScsiResponse {
        if cdb.len() < 10 {
            return ScsiResponse::check_condition(0x05, 0x24, 0x00);
        }

        let lba = u64::from(u32::from_be_bytes([cdb[2], cdb[3], cdb[4], cdb[5]]));
        let blocks = u64::from(u16::from_be_bytes([cdb[7], cdb[8]]));
        self.write_blocks(lba, blocks, data_out)
    }

    fn write_blocks(&mut self, lba: u64, blocks: u64, data_out: &[u8]) -> ScsiResponse {
        if blocks == 0 {
            return if data_out.is_empty() {
                ScsiResponse::good(Vec::new())
            } else {
                ScsiResponse::check_condition(0x05, 0x1A, 0x00)
            };
        }

        let Some(expected_length) = transfer_length(blocks, self.disk.logical_block_size_bytes())
        else {
            return ScsiResponse::check_condition(0x05, 0x24, 0x00);
        };
        if data_out.len() != expected_length {
            return ScsiResponse::check_condition(0x05, 0x1A, 0x00);
        }

        match self.disk.write_blocks(lba, data_out) {
            Ok(()) => ScsiResponse::good(Vec::new()),
            Err(error) => storage_error(error),
        }
    }
}

fn transfer_length(blocks: u64, block_size: u32) -> Option<usize> {
    let length = usize::try_from(blocks)
        .ok()
        .and_then(|count| count.checked_mul(block_size as usize))?;
    (length <= MAX_SCSI_TRANSFER_BYTES).then_some(length)
}

fn storage_error(error: CowDiskError) -> ScsiResponse {
    match error {
        CowDiskError::RangeOutOfBounds => ScsiResponse::check_condition(0x05, 0x21, 0x00),
        CowDiskError::UnalignedWrite | CowDiskError::BufferLengthMismatch { .. } => {
            ScsiResponse::check_condition(0x05, 0x1A, 0x00)
        }
        CowDiskError::InvalidBlockSize | CowDiskError::AliasedPaths => {
            ScsiResponse::check_condition(0x05, 0x24, 0x00)
        }
        CowDiskError::Image(_)
        | CowDiskError::Journal(_)
        | CowDiskError::Io(_)
        | CowDiskError::GeometryMismatch
        | CowDiskError::DisposablePathExists => ScsiResponse::check_condition(0x03, 0x11, 0x00),
        // The live disk is blocked until its journal is replayed by reopening
        // the target. Report the logical unit as not ready to SCSI initiators.
        CowDiskError::Poisoned => ScsiResponse::check_condition(0x02, 0x04, 0x02),
    }
}

#[cfg(test)]
mod tests {
    use super::{ScsiStatus, ScsiTarget};
    use rustdisk_image::cow::{CowDisk, OverlayMode};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct DiskFiles {
        base: PathBuf,
        overlay: PathBuf,
        journal: PathBuf,
    }

    impl DiskFiles {
        fn new() -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let stem = format!("rustdisk-scsi-{}-{id}", std::process::id());
            let root = std::env::temp_dir();
            let base = root.join(format!("{stem}.base"));
            let overlay = root.join(format!("{stem}.overlay"));
            let journal = root.join(format!("{stem}.journal"));
            fs::write(&base, vec![0x44; 4096]).expect("create base image");
            Self {
                base,
                overlay,
                journal,
            }
        }

        fn target(&self) -> ScsiTarget {
            let disk = CowDisk::open(
                &self.base,
                &self.overlay,
                &self.journal,
                512,
                OverlayMode::Persistent,
            )
            .expect("open COW disk");
            ScsiTarget::new(disk)
        }
    }

    impl Drop for DiskFiles {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.base);
            let _ = fs::remove_file(&self.overlay);
            let _ = fs::remove_file(&self.journal);
        }
    }

    fn cdb10(opcode: u8, lba: u32, blocks: u16) -> [u8; 10] {
        let mut cdb = [0_u8; 10];
        cdb[0] = opcode;
        cdb[2..6].copy_from_slice(&lba.to_be_bytes());
        cdb[7..9].copy_from_slice(&blocks.to_be_bytes());
        cdb
    }

    #[test]
    fn inquiry_returns_stable_rustdisk_identity() {
        let files = DiskFiles::new();
        let mut target = files.target();
        let cdb = [0x12, 0, 0, 0, 36, 0];
        let response = target.execute(&cdb, &[]);
        assert_eq!(response.status, ScsiStatus::Good);
        assert_eq!(&response.data[8..16], b"RUSTDISK");
        assert_eq!(&response.data[16..32], b"VIRTUAL DISK    ");
    }

    #[test]
    fn read_capacity_reports_last_lba_and_block_size() {
        let files = DiskFiles::new();
        let mut target = files.target();
        let response = target.execute(&[0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0], &[]);
        assert_eq!(response.status, ScsiStatus::Good);
        assert_eq!(
            u32::from_be_bytes(response.data[0..4].try_into().unwrap()),
            7
        );
        assert_eq!(
            u32::from_be_bytes(response.data[4..8].try_into().unwrap()),
            512
        );
    }

    fn cdb16(opcode: u8, lba: u64, blocks: u32) -> [u8; 16] {
        let mut cdb = [0_u8; 16];
        cdb[0] = opcode;
        cdb[2..10].copy_from_slice(&lba.to_be_bytes());
        cdb[10..14].copy_from_slice(&blocks.to_be_bytes());
        cdb
    }

    #[test]
    fn read_capacity_16_reports_last_lba_and_block_size() {
        let files = DiskFiles::new();
        let mut target = files.target();
        let mut cdb = [0_u8; 16];
        cdb[0] = 0x9E;
        cdb[1] = 0x10;
        cdb[10..14].copy_from_slice(&32_u32.to_be_bytes());
        let response = target.execute(&cdb, &[]);
        assert_eq!(response.status, ScsiStatus::Good);
        assert_eq!(
            u64::from_be_bytes(response.data[0..8].try_into().unwrap()),
            7
        );
        assert_eq!(
            u32::from_be_bytes(response.data[8..12].try_into().unwrap()),
            512
        );
    }

    #[test]
    fn write_16_then_read_16_uses_the_client_overlay() {
        let files = DiskFiles::new();
        let mut target = files.target();
        let write = cdb16(0x8A, 4, 1);
        assert_eq!(
            target.execute(&write, &vec![0xBC; 512]).status,
            ScsiStatus::Good
        );

        let read = cdb16(0x88, 4, 1);
        let response = target.execute(&read, &[]);
        assert_eq!(response.status, ScsiStatus::Good);
        assert_eq!(response.data, vec![0xBC; 512]);
    }

    #[test]
    fn rejects_transfer_above_the_configured_command_limit() {
        let files = DiskFiles::new();
        let mut target = files.target();
        let response = target.execute(&cdb16(0x88, 0, 32_769), &[]);
        assert_eq!(response.status, ScsiStatus::CheckCondition);
        assert_eq!(response.sense.expect("sense").asc, 0x24);
    }

    #[test]
    fn request_sense_returns_the_previous_check_condition() {
        let files = DiskFiles::new();
        let mut target = files.target();
        let failed = target.execute(&cdb10(0x28, 8, 1), &[]);
        assert_eq!(failed.status, ScsiStatus::CheckCondition);

        let request_sense = [0x03, 0, 0, 0, 18, 0];
        let response = target.execute(&request_sense, &[]);
        assert_eq!(response.status, ScsiStatus::Good);
        assert_eq!(response.data[2], 0x05);
        assert_eq!(response.data[12], 0x21);
    }

    #[test]
    fn write_then_read_uses_the_client_overlay() {
        let files = DiskFiles::new();
        let mut target = files.target();
        let write = cdb10(0x2A, 3, 1);
        let response = target.execute(&write, &vec![0xA9; 512]);
        assert_eq!(response.status, ScsiStatus::Good);

        let read = cdb10(0x28, 3, 1);
        let response = target.execute(&read, &[]);
        assert_eq!(response.status, ScsiStatus::Good);
        assert_eq!(response.data, vec![0xA9; 512]);
        assert_eq!(fs::read(&files.base).expect("read base"), vec![0x44; 4096]);
    }

    #[test]
    fn out_of_range_read_returns_check_condition() {
        let files = DiskFiles::new();
        let mut target = files.target();
        let response = target.execute(&cdb10(0x28, 8, 1), &[]);
        assert_eq!(response.status, ScsiStatus::CheckCondition);
        assert_eq!(response.sense.expect("sense").asc, 0x21);
    }

    #[test]
    fn write_rejects_a_mismatched_data_out_length() {
        let files = DiskFiles::new();
        let mut target = files.target();
        let response = target.execute(&cdb10(0x2A, 0, 1), &[0xAA; 511]);
        assert_eq!(response.status, ScsiStatus::CheckCondition);
        assert_eq!(response.sense.expect("sense").asc, 0x1A);
    }

    #[test]
    fn poisoned_overlay_reports_not_ready_until_target_is_reopened() {
        let files = DiskFiles::new();
        let backup = files.overlay.with_extension("overlay-backup");
        let mut target = files.target();

        // The journal commit succeeds, but applying it fails while the
        // overlay path is unavailable. The target must not serve stale base
        // data after that uncertain write outcome.
        fs::rename(&files.overlay, &backup).expect("hide overlay image");
        let write = cdb10(0x2A, 1, 1);
        let write_response = target.execute(&write, &[0xC3; 512]);
        assert_eq!(write_response.status, ScsiStatus::CheckCondition);

        let read = cdb10(0x28, 1, 1);
        let read_response = target.execute(&read, &[]);
        assert_eq!(read_response.status, ScsiStatus::CheckCondition);
        let sense = read_response.sense.expect("not-ready sense");
        assert_eq!(sense.key, 0x02);
        assert_eq!(sense.asc, 0x04);
        assert_eq!(sense.ascq, 0x02);

        drop(target);
        fs::rename(&backup, &files.overlay).expect("restore overlay image");

        let mut recovered = files.target();
        let recovered_data = recovered.execute(&read, &[]);
        assert_eq!(recovered_data.status, ScsiStatus::Good);
        assert_eq!(recovered_data.data, vec![0xC3; 512]);
    }

    #[test]
    fn unsupported_commands_return_illegal_request() {
        let files = DiskFiles::new();
        let mut target = files.target();
        let response = target.execute(&[0xFF, 0, 0, 0, 0, 0], &[]);
        assert_eq!(response.status, ScsiStatus::CheckCondition);
        assert_eq!(response.sense.expect("sense").key, 0x05);
    }
}
