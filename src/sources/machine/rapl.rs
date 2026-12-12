//! The Power Estimate from RAPL energy counters under `sys/class/powercap/`.

use std::fs;
use std::path::Path;
use std::sync::Mutex;

use crate::sources::SourceError;

/// The Power Estimate in watts: the CPU package's own report of its electrical draw, from its RAPL energy
/// counters. It is not the wall-socket draw of the Machine. Each value is `None` on the first read, which has
/// nothing to compare with.
#[derive(Clone, Debug, PartialEq)]
pub struct PowerEstimate {
    /// The whole CPU package (`intel-rapl:0`).
    pub package_watts: Option<f64>,
    /// The cores (`intel-rapl:0:0`).
    pub core_watts: Option<f64>,
    /// The rest of the package, such as the integrated GPU (`intel-rapl:0:1`).
    pub uncore_watts: Option<f64>,
}

/// The RAPL zones read, relative to `sys/class/powercap/`.
const PACKAGE: &str = "intel-rapl:0";
const CORE: &str = "intel-rapl:0/intel-rapl:0:0";
const UNCORE: &str = "intel-rapl:0/intel-rapl:0:1";

/// The Power Estimate since the read kept in `previous`, which this read replaces. A failed read forgets the
/// previous counters, so the next good read starts afresh.
pub(super) fn read_power(
    root: &Path,
    previous: &Mutex<Option<EnergySample>>,
) -> Result<PowerEstimate, SourceError> {
    let mut previous = previous.lock().unwrap();
    let before = previous.take();
    let now = EnergySample::read(root)?;
    *previous = Some(now);
    Ok(now.power_since(before))
}

/// One read of the energy counters, with the Machine's uptime when they were read.
#[derive(Clone, Copy, Debug)]
pub(super) struct EnergySample {
    uptime_seconds: f64,
    package: EnergyCounter,
    core: EnergyCounter,
    uncore: EnergyCounter,
}

/// One RAPL zone's energy counter, in microjoules, and the value after which it wraps to zero.
#[derive(Clone, Copy, Debug)]
struct EnergyCounter {
    energy_uj: u64,
    max_energy_range_uj: u64,
}

impl EnergyCounter {
    /// Microjoules used between `before` and `self`, across at most one wrap-around.
    fn used_since(self, before: EnergyCounter) -> Option<u64> {
        if self.energy_uj >= before.energy_uj {
            Some(self.energy_uj - before.energy_uj)
        } else {
            before
                .max_energy_range_uj
                .checked_sub(before.energy_uj)?
                .checked_add(self.energy_uj)
        }
    }
}

impl EnergySample {
    /// Read the counters under `root`, with `root/proc/uptime` as the time they were read. Reading `energy_uj`
    /// needs root on the host.
    fn read(root: &Path) -> Result<Self, SourceError> {
        let powercap = root.join("sys/class/powercap");
        Ok(Self {
            uptime_seconds: read_uptime(root)?,
            package: read_counter(&powercap.join(PACKAGE))?,
            core: read_counter(&powercap.join(CORE))?,
            uncore: read_counter(&powercap.join(UNCORE))?,
        })
    }

    /// The Power Estimate between `before` and `self`, or no watts when there is nothing to compare with.
    fn power_since(self, before: Option<EnergySample>) -> PowerEstimate {
        let no_watts = PowerEstimate {
            package_watts: None,
            core_watts: None,
            uncore_watts: None,
        };
        let Some(before) = before else {
            return no_watts; // The first read.
        };
        let seconds = self.uptime_seconds - before.uptime_seconds;
        if seconds <= 0.0 {
            return no_watts; // A reboot, or no time passed.
        }
        let watts = |now: EnergyCounter, then: EnergyCounter| {
            now.used_since(then).map(|uj| uj as f64 / 1e6 / seconds)
        };
        PowerEstimate {
            package_watts: watts(self.package, before.package),
            core_watts: watts(self.core, before.core),
            uncore_watts: watts(self.uncore, before.uncore),
        }
    }
}

fn read_counter(zone: &Path) -> Result<EnergyCounter, SourceError> {
    Ok(EnergyCounter {
        energy_uj: read_microjoules(&zone.join("energy_uj"))?,
        max_energy_range_uj: read_microjoules(&zone.join("max_energy_range_uj"))?,
    })
}

/// Seconds since boot: the first field of `proc/uptime`.
fn read_uptime(root: &Path) -> Result<f64, SourceError> {
    let path = root.join("proc/uptime");
    let text = read(&path)?;
    text.split_whitespace()
        .next()
        .and_then(|f| f.parse().ok())
        .ok_or_else(|| SourceError(format!("bad uptime {text:?} in {}", path.display())))
}

fn read_microjoules(path: &Path) -> Result<u64, SourceError> {
    let text = read(path)?;
    text.trim()
        .parse()
        .map_err(|_| SourceError(format!("bad number {text:?} in {}", path.display())))
}

fn read(path: &Path) -> Result<String, SourceError> {
    fs::read_to_string(path)
        .map_err(|e| SourceError(format!("cannot read {}: {e}", path.display())))
}
