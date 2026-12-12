//! Seam 2: the real Machine source's full Usage (per-core CPU, load, swap, uptime, network and disk throughput),
//! pointed at fixture `/proc` snapshots. Expected values are worked out in `tests/fixtures/machine/README.md`, under
//! "Full Machine Usage".

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use homelab_dashboard::sources::{
    MachineReading, MachineSource, NetworkInterface, ProcMachineSource,
};

const GIB: u64 = 1024 * 1024 * 1024;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/machine")
        .join(name)
}

/// Replace `root`'s whole tree with a copy of a fixture snapshot.
fn install(snapshot: &str, root: &Path) {
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            fs::remove_dir_all(path).unwrap();
        } else {
            fs::remove_file(path).unwrap();
        }
    }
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

/// The reading after the source has seen `first`, then `second`.
fn read_twice(first: &str, second: &str) -> MachineReading {
    let root = tempfile::tempdir().unwrap();
    let source = ProcMachineSource::new(root.path());
    install(first, root.path());
    source.read().unwrap();
    install(second, root.path());
    source.read().unwrap()
}

fn read_once(snapshot: &str) -> MachineReading {
    let root = tempfile::tempdir().unwrap();
    install(snapshot, root.path());
    ProcMachineSource::new(root.path()).read().unwrap()
}

fn assert_close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-9,
        "expected {expected}, got {actual}"
    );
}

#[test]
fn per_core_cpu_percent_is_busy_time_of_each_core_between_two_reads() {
    let reading = read_twice("before", "after");

    let cores = reading
        .usage
        .per_core_cpu_percent
        .expect("per-core CPU % on the second read");
    assert_eq!(cores.len(), 4);
    for (actual, expected) in cores.into_iter().zip([80.0, 40.0, 20.0, 20.0]) {
        assert_close(actual, expected);
    }
}

#[test]
fn first_read_has_no_per_core_cpu_percent() {
    let reading = read_once("before");

    assert_eq!(reading.usage.per_core_cpu_percent, None);
}

#[test]
fn load_average_comes_from_loadavg() {
    let reading = read_once("before");

    let load = reading.usage.load_average.expect("load average");
    assert_close(load.one, 0.50);
    assert_close(load.five, 1.25);
    assert_close(load.fifteen, 2.00);
}

#[test]
fn swap_used_is_total_minus_free() {
    let reading = read_once("before");

    let swap = reading.usage.swap.expect("swap");
    assert_eq!(swap.total_bytes, 4 * GIB);
    assert_eq!(swap.used_bytes, GIB);
}

#[test]
fn uptime_comes_from_the_first_field_of_proc_uptime() {
    let reading = read_once("after");

    assert_eq!(reading.usage.uptime, Some(Duration::from_secs(100_010)));
}

#[test]
fn values_whose_proc_file_is_missing_are_left_out_without_failing_the_reading() {
    let root = tempfile::tempdir().unwrap();
    install("before", root.path());
    fs::remove_file(root.path().join("proc/loadavg")).unwrap();
    fs::remove_file(root.path().join("proc/uptime")).unwrap();

    let reading = ProcMachineSource::new(root.path()).read().unwrap();

    assert_eq!(reading.usage.load_average, None);
    assert_eq!(reading.usage.uptime, None);
    assert!(reading.usage.swap.is_some());
}

fn interface_names(reading: &MachineReading) -> Vec<&str> {
    reading
        .usage
        .network
        .iter()
        .map(|i| i.name.as_str())
        .collect()
}

fn br0_and_tailscale0(reading: &MachineReading) -> [&NetworkInterface; 2] {
    match &reading.usage.network[..] {
        [br0, tailscale0] if br0.name == "br0" && tailscale0.name == "tailscale0" => {
            [br0, tailscale0]
        }
        other => panic!("expected br0 and tailscale0, got {other:?}"),
    }
}

#[test]
fn network_is_the_hosts_read_through_process_1_not_the_containers_own() {
    let reading = read_once("before");

    let names = interface_names(&reading);
    assert!(!names.contains(&"eth0"), "container's eth0 in {names:?}");
    assert!(names.contains(&"br0"), "host's br0 missing from {names:?}");
}

#[test]
fn virtual_interfaces_and_loopback_are_skipped_so_only_real_ones_remain() {
    let reading = read_once("before");

    assert_eq!(interface_names(&reading), ["br0", "tailscale0"]);
}

#[test]
fn first_read_lists_interfaces_without_throughput() {
    let reading = read_once("before");

    assert!(reading.usage.network.iter().all(|i| i.throughput.is_none()));
}

#[test]
fn network_throughput_is_the_byte_difference_over_the_uptime_between_two_reads() {
    let reading = read_twice("before", "after");

    let [br0, tailscale0] = br0_and_tailscale0(&reading);
    let br0 = br0.throughput.expect("br0 throughput");
    assert_close(br0.in_bytes_per_second, 1_000_000.0);
    assert_close(br0.out_bytes_per_second, 500_000.0);
    let tailscale0 = tailscale0.throughput.expect("tailscale0 throughput");
    assert_close(tailscale0.in_bytes_per_second, 100_000.0);
    assert_close(tailscale0.out_bytes_per_second, 20_000.0);
}

#[test]
fn disk_throughput_of_sda_is_the_sector_difference_in_bytes_over_the_uptime() {
    let reading = read_twice("before", "after");

    let disk = reading.usage.disk_io.expect("sda throughput");
    assert_close(disk.read_bytes_per_second, 1_048_576.0);
    assert_close(disk.write_bytes_per_second, 2_097_152.0);
}

#[test]
fn first_read_has_no_disk_throughput() {
    let reading = read_once("before");

    assert_eq!(reading.usage.disk_io, None);
}

#[test]
fn counters_that_go_backwards_give_no_throughput() {
    let reading = read_twice("before", "reset");

    let [br0, tailscale0] = br0_and_tailscale0(&reading);
    assert_eq!(br0.throughput, None);
    assert!(tailscale0.throughput.is_some());
    assert_eq!(reading.usage.disk_io, None);
}

#[test]
fn no_throughput_when_uptime_did_not_advance() {
    let reading = read_twice("before", "before");

    assert!(reading.usage.network.iter().all(|i| i.throughput.is_none()));
    assert_eq!(reading.usage.disk_io, None);
}
