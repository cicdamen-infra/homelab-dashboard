//! Disk read and write throughput of the Machine's SSD, from `/proc/diskstats`.

use super::usage::per_second;

/// The drive whose throughput is read: the Machine's only SSD.
const DRIVE: &str = "sda";

/// `/proc/diskstats` counts in 512-byte sectors, whatever the drive's own sector size.
const SECTOR_BYTES: u64 = 512;

/// Bytes per second read from and written to the drive.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct DiskThroughput {
    pub read_bytes_per_second: f64,
    pub write_bytes_per_second: f64,
}

/// Sectors read and written by the drive since boot.
#[derive(Clone, Copy, Debug)]
pub(super) struct DiskCounters {
    sectors_read: u64,
    sectors_written: u64,
}

/// The drive's line of `/proc/diskstats`: `major minor name reads merged sectors_read ms writes merged
/// sectors_written ...`.
pub(super) fn parse_diskstats(diskstats: &str) -> Option<DiskCounters> {
    diskstats.lines().find_map(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.get(2) != Some(&DRIVE) {
            return None;
        }
        Some(DiskCounters {
            sectors_read: fields.get(5)?.parse().ok()?,
            sectors_written: fields.get(9)?.parse().ok()?,
        })
    })
}

/// Throughput between two reads `elapsed_seconds` apart. `None` when either read or the elapsed time is missing.
pub(super) fn throughput(
    before: Option<DiskCounters>,
    now: Option<DiskCounters>,
    elapsed_seconds: Option<f64>,
) -> Option<DiskThroughput> {
    let (before, now, elapsed_seconds) = (before?, now?, elapsed_seconds?);
    let bytes = |sectors: u64| sectors.checked_mul(SECTOR_BYTES);
    Some(DiskThroughput {
        read_bytes_per_second: per_second(
            bytes(before.sectors_read)?,
            bytes(now.sectors_read)?,
            elapsed_seconds,
        )?,
        write_bytes_per_second: per_second(
            bytes(before.sectors_written)?,
            bytes(now.sectors_written)?,
            elapsed_seconds,
        )?,
    })
}
