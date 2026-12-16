mod disk;
mod hwmon;
mod net;
mod rapl;
mod storage;
mod usage;

use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

use super::{MachineReading, MachineSource, Memory, SourceError};

pub use disk::DiskThroughput;
pub use hwmon::{CoreTemperature, CpuTemperature};
pub use net::{NetworkInterface, NetworkThroughput};
pub use rapl::PowerEstimate;
pub use storage::{
    FilesystemSpace, HostStorageSource, RawSpace, RootBreakdown, SpaceReader, Statfs, StorageSpace,
    VolumeFolder,
};
pub use usage::{LoadAverage, Swap, UsageDetail};

/// The real Machine source: reads `proc/` and `sys/` under a root folder (`/` in production, the host's `/proc`
/// and `/sys` mounted read-only; a fixture folder in tests).
pub struct ProcMachineSource {
    root: PathBuf,
    /// CPU counters from the previous read, to compute busy % from the difference.
    previous_cpu: Mutex<Option<CpuTimes>>,
    /// Counters from the previous read for the full Usage: per-core CPU, network and disk.
    previous_usage: Mutex<Option<usage::Counters>>,
    /// RAPL energy counters from the previous read, to compute the Power Estimate from the difference.
    previous_energy: Mutex<Option<rapl::EnergySample>>,
}

impl ProcMachineSource {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            previous_cpu: Mutex::new(None),
            previous_usage: Mutex::new(None),
            previous_energy: Mutex::new(None),
        }
    }

    fn read_proc(&self, file: &str) -> Result<String, SourceError> {
        let path = self.root.join("proc").join(file);
        fs::read_to_string(&path)
            .map_err(|e| SourceError(format!("cannot read {}: {e}", path.display())))
    }
}

impl MachineSource for ProcMachineSource {
    fn read(&self) -> Result<MachineReading, SourceError> {
        let meminfo = self.read_proc("meminfo")?;
        let memory = parse_meminfo(&meminfo)?;
        let stat = self.read_proc("stat")?;
        let now = parse_cpu_times(&stat)?;
        let usage = self.read_usage(&stat, &meminfo);

        let mut previous = self.previous_cpu.lock().unwrap();
        let cpu_percent = previous.and_then(|before| now.busy_percent_since(before));
        *previous = Some(now);

        Ok(MachineReading {
            cpu_percent,
            memory,
            usage,
            temperature: hwmon::read_cpu_temperature(&self.root),
            power: rapl::read_power(&self.root, &self.previous_energy),
        })
    }
}

/// Jiffies from the aggregate `cpu` line of `/proc/stat`.
#[derive(Clone, Copy, Debug)]
struct CpuTimes {
    total: u64,
    idle: u64,
}

impl CpuTimes {
    /// Busy % between `before` and `self`. `None` when no time passed or the counters went backwards (a reboot).
    fn busy_percent_since(self, before: CpuTimes) -> Option<f64> {
        let total = self.total.checked_sub(before.total)?;
        let idle = self.idle.checked_sub(before.idle)?;
        if total == 0 || idle > total {
            return None;
        }
        Some((total - idle) as f64 / total as f64 * 100.0)
    }
}

fn parse_cpu_times(stat: &str) -> Result<CpuTimes, SourceError> {
    let line = stat
        .lines()
        .find(|l| l.split_whitespace().next() == Some("cpu"))
        .ok_or_else(|| SourceError("no aggregate cpu line in /proc/stat".into()))?;
    parse_cpu_line(line)
}

/// Jiffies from one `cpu` or `cpuN` line of `/proc/stat`.
fn parse_cpu_line(line: &str) -> Result<CpuTimes, SourceError> {
    let fields: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .map(|f| {
            f.parse()
                .map_err(|_| SourceError(format!("bad number {f:?} in /proc/stat cpu line")))
        })
        .collect::<Result<_, _>>()?;
    if fields.len() < 4 {
        return Err(SourceError("too few fields in /proc/stat cpu line".into()));
    }
    // user nice system idle iowait irq softirq steal; guest and guest_nice are already included in user and nice.
    let total = fields.iter().take(8).sum();
    let idle = fields[3] + fields.get(4).copied().unwrap_or(0);
    Ok(CpuTimes { total, idle })
}

fn parse_meminfo(meminfo: &str) -> Result<Memory, SourceError> {
    let kib = |key: &str| {
        meminfo_bytes(meminfo, key).ok_or_else(|| SourceError(format!("no {key} in /proc/meminfo")))
    };
    Ok(Memory {
        total_bytes: kib("MemTotal")?,
        available_bytes: kib("MemAvailable")?,
    })
}

/// The value of `key` in `/proc/meminfo`, which counts in kB (KiB), in bytes.
fn meminfo_bytes(meminfo: &str, key: &str) -> Option<u64> {
    meminfo
        .lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))
        .and_then(|rest| rest.trim().strip_suffix("kB")?.trim().parse::<u64>().ok())
        .map(|kib| kib * 1024)
}
