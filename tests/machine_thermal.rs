//! Seam 2: the real Machine source's Temperature and Power Estimate, pointed at fixture `/proc` and `/sys`
//! snapshots. Expected values are worked out in `tests/fixtures/machine/README.md`.

use std::fs;
use std::path::{Path, PathBuf};

use homelab_dashboard::sources::{
    CoreTemperature, MachineSource, PowerEstimate, ProcMachineSource,
};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/machine")
        .join(name)
}

/// Copy a whole fixture snapshot into `root`, overwriting the files it has.
fn install(snapshot: &str, root: &Path) {
    copy_tree(&fixture(snapshot), root);
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

#[test]
fn reads_package_and_core_temperatures_from_coretemp() {
    let root = tempfile::tempdir().unwrap();
    install("before", root.path());

    let reading = ProcMachineSource::new(root.path()).read().unwrap();

    let temperature = reading.temperature.expect("CPU Temperature");
    assert_eq!(temperature.package_celsius, 55.0);
    assert_eq!(
        temperature.cores,
        vec![
            core("Core 0", 50.0),
            core("Core 1", 51.0),
            core("Core 2", 52.0),
            core("Core 3", 53.0),
        ]
    );
}

fn core(label: &str, celsius: f64) -> CoreTemperature {
    CoreTemperature {
        label: label.into(),
        celsius,
    }
}

#[test]
fn ignores_the_acpitz_sensor() {
    let root = tempfile::tempdir().unwrap();
    install("before", root.path());

    let reading = ProcMachineSource::new(root.path()).read().unwrap();

    // acpitz reads 99 °C in the fixture; no reported Temperature may come from it.
    let temperature = reading.temperature.expect("CPU Temperature");
    assert_ne!(temperature.package_celsius, 99.0);
    assert!(temperature.cores.iter().all(|c| c.celsius != 99.0));
    assert_eq!(temperature.cores.len(), 4);
}

#[test]
fn follows_hwmon_symlinks_as_on_the_host() {
    let root = tempfile::tempdir().unwrap();
    install("before", root.path());
    // On the host, sys/class/hwmon/hwmonN are symlinks into sys/devices/.
    let hwmon = root.path().join("sys/class/hwmon");
    let devices = root.path().join("sys/devices/platform");
    fs::create_dir_all(&devices).unwrap();
    for name in ["hwmon0", "hwmon1"] {
        fs::rename(hwmon.join(name), devices.join(name)).unwrap();
        std::os::unix::fs::symlink(devices.join(name), hwmon.join(name)).unwrap();
    }

    let reading = ProcMachineSource::new(root.path()).read().unwrap();

    assert_eq!(
        reading
            .temperature
            .expect("CPU Temperature")
            .package_celsius,
        55.0
    );
}

#[test]
fn first_read_has_no_power_estimate_because_there_is_nothing_to_compare_with() {
    let root = tempfile::tempdir().unwrap();
    install("before", root.path());

    let reading = ProcMachineSource::new(root.path()).read().unwrap();

    assert_eq!(
        reading.power,
        Ok(PowerEstimate {
            package_watts: None,
            core_watts: None,
            uncore_watts: None,
        })
    );
}

#[test]
fn power_estimate_is_energy_used_between_two_reads_over_the_elapsed_uptime() {
    let root = tempfile::tempdir().unwrap();
    let source = ProcMachineSource::new(root.path());
    install("before", root.path());
    source.read().unwrap();

    install("after", root.path());
    let reading = source.read().unwrap();

    assert_eq!(
        reading.power,
        Ok(PowerEstimate {
            package_watts: Some(6.0),
            core_watts: Some(4.0),
            uncore_watts: Some(0.5),
        })
    );
}

#[test]
fn power_estimate_counts_across_a_counter_wrap_around() {
    let root = tempfile::tempdir().unwrap();
    let source = ProcMachineSource::new(root.path());
    let package_energy = root
        .path()
        .join("sys/class/powercap/intel-rapl:0/energy_uj");
    // The package counter is 10 J short of its max_energy_range_uj (262143328850) ...
    install("before", root.path());
    fs::write(&package_energy, "262133328850\n").unwrap();
    source.read().unwrap();

    // ... and wraps to 70 J: 80 J used in 10 s.
    install("after", root.path());
    fs::write(&package_energy, "70000000\n").unwrap();
    let reading = source.read().unwrap();

    let power = reading.power.expect("Power Estimate");
    assert_eq!(power.package_watts, Some(8.0));
    assert_eq!(power.core_watts, Some(4.0));
}

#[test]
fn unreadable_rapl_fails_only_the_power_estimate() {
    let root = tempfile::tempdir().unwrap();
    install("before", root.path());
    // As when energy_uj can't be read, for example when not running as root.
    fs::remove_file(
        root.path()
            .join("sys/class/powercap/intel-rapl:0/energy_uj"),
    )
    .unwrap();

    let reading = ProcMachineSource::new(root.path()).read().unwrap();

    assert!(reading.power.is_err(), "got {:?}", reading.power);
    assert_eq!(
        reading
            .temperature
            .expect("CPU Temperature")
            .package_celsius,
        55.0
    );
    assert_eq!(reading.memory.total_bytes, 11 * 1024 * 1024 * 1024);
}

#[test]
fn missing_rapl_zone_fails_only_the_power_estimate() {
    let root = tempfile::tempdir().unwrap();
    install("before", root.path());
    fs::remove_dir_all(
        root.path()
            .join("sys/class/powercap/intel-rapl:0/intel-rapl:0:1"),
    )
    .unwrap();

    let reading = ProcMachineSource::new(root.path()).read().unwrap();

    assert!(reading.power.is_err(), "got {:?}", reading.power);
    assert!(reading.temperature.is_ok(), "got {:?}", reading.temperature);
}

#[test]
fn missing_coretemp_fails_only_the_temperature() {
    let root = tempfile::tempdir().unwrap();
    install("before", root.path());
    fs::remove_dir_all(root.path().join("sys/class/hwmon/hwmon1")).unwrap();

    let reading = ProcMachineSource::new(root.path()).read().unwrap();

    assert!(
        reading.temperature.is_err(),
        "got {:?}",
        reading.temperature
    );
    assert!(reading.power.is_ok(), "got {:?}", reading.power);
}
