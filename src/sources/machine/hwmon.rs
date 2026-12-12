//! CPU Temperature from the `coretemp` hwmon under `sys/class/hwmon/`.

use std::fs;
use std::path::{Path, PathBuf};

use crate::sources::SourceError;

/// CPU Temperature: the package and each core, in °C.
#[derive(Clone, Debug, PartialEq)]
pub struct CpuTemperature {
    pub package_celsius: f64,
    /// Each core in core order, labelled as the sensor names it, such as "Core 0".
    pub cores: Vec<CoreTemperature>,
}

/// The Temperature of one CPU core.
#[derive(Clone, Debug, PartialEq)]
pub struct CoreTemperature {
    pub label: String,
    pub celsius: f64,
}

/// The hwmon `name` of the CPU's own sensor. Others, such as `acpitz`, are ignored.
const CORETEMP: &str = "coretemp";

/// Read the `coretemp` hwmon under `root/sys/class/hwmon/`. On the host its entries are symlinks, which are
/// followed.
pub(super) fn read_cpu_temperature(root: &Path) -> Result<CpuTemperature, SourceError> {
    let dir = find_coretemp(&root.join("sys/class/hwmon"))?;

    let mut sensors = Vec::new();
    for entry in fs::read_dir(&dir).map_err(|e| cannot_read(&dir, e))? {
        let entry = entry.map_err(|e| cannot_read(&dir, e))?;
        let name = entry.file_name();
        let Some(index) = name
            .to_str()
            .and_then(|n| n.strip_prefix("temp")?.strip_suffix("_input"))
            .and_then(|i| i.parse::<u32>().ok())
        else {
            continue;
        };
        let label = read_trimmed(&dir.join(format!("temp{index}_label")))?;
        let input = read_trimmed(&entry.path())?;
        let millidegrees: f64 = input.parse().map_err(|_| {
            SourceError(format!(
                "bad temperature {input:?} in {}",
                entry.path().display()
            ))
        })?;
        sensors.push(Sensor {
            index,
            label,
            celsius: millidegrees / 1000.0,
        });
    }
    sensors.sort_by_key(|sensor| sensor.index);

    let package_celsius = sensors
        .iter()
        .find(|sensor| sensor.label.starts_with("Package id"))
        .map(|sensor| sensor.celsius)
        .ok_or_else(|| SourceError(format!("no package temperature in {}", dir.display())))?;
    let cores = sensors
        .into_iter()
        .filter(|sensor| sensor.label.starts_with("Core "))
        .map(|Sensor { label, celsius, .. }| CoreTemperature { label, celsius })
        .collect();
    Ok(CpuTemperature {
        package_celsius,
        cores,
    })
}

/// One `tempK_*` sensor of the hwmon, with its number K.
struct Sensor {
    index: u32,
    label: String,
    celsius: f64,
}

/// The hwmon folder whose `name` is `coretemp`.
fn find_coretemp(hwmon: &Path) -> Result<PathBuf, SourceError> {
    for entry in fs::read_dir(hwmon).map_err(|e| cannot_read(hwmon, e))? {
        let dir = entry.map_err(|e| cannot_read(hwmon, e))?.path();
        if read_trimmed(&dir.join("name")).is_ok_and(|name| name == CORETEMP) {
            return Ok(dir);
        }
    }
    Err(SourceError(format!(
        "no {CORETEMP} sensor in {}",
        hwmon.display()
    )))
}

fn read_trimmed(path: &Path) -> Result<String, SourceError> {
    fs::read_to_string(path)
        .map(|s| s.trim().to_owned())
        .map_err(|e| cannot_read(path, e))
}

fn cannot_read(path: &Path, e: std::io::Error) -> SourceError {
    SourceError(format!("cannot read {}: {e}", path.display()))
}
