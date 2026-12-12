//! Seam 2: the real Machine source, pointed at fixture `/proc` snapshots. Expected values are worked out in
//! `tests/fixtures/machine/README.md`.

use std::fs;
use std::path::Path;

use homelab_dashboard::sources::{MachineSource, ProcMachineSource};

const GIB: u64 = 1024 * 1024 * 1024;

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/machine")
        .join(name)
}

/// Copy a fixture snapshot's `proc/` into `root`, replacing what was there.
fn install(snapshot: &str, root: &Path) {
    let proc_dir = root.join("proc");
    fs::create_dir_all(&proc_dir).unwrap();
    for file in ["stat", "meminfo"] {
        fs::copy(
            fixture(snapshot).join("proc").join(file),
            proc_dir.join(file),
        )
        .unwrap();
    }
}

#[test]
fn reads_memory_from_meminfo() {
    let root = tempfile::tempdir().unwrap();
    install("before", root.path());

    let reading = ProcMachineSource::new(root.path()).read().unwrap();

    assert_eq!(reading.memory.total_bytes, 11 * GIB);
    assert_eq!(reading.memory.available_bytes, 7 * GIB);
    assert_eq!(reading.memory.used_bytes(), 4 * GIB);
}

#[test]
fn first_read_has_no_cpu_percent_because_there_is_nothing_to_compare_with() {
    let root = tempfile::tempdir().unwrap();
    install("before", root.path());

    let reading = ProcMachineSource::new(root.path()).read().unwrap();

    assert_eq!(reading.cpu_percent, None);
}

#[test]
fn cpu_percent_is_busy_time_between_two_reads() {
    let root = tempfile::tempdir().unwrap();
    let source = ProcMachineSource::new(root.path());
    install("before", root.path());
    source.read().unwrap();

    install("after", root.path());
    let reading = source.read().unwrap();

    let cpu = reading.cpu_percent.expect("CPU % on the second read");
    assert!((cpu - 40.0).abs() < 1e-9, "expected 40%, got {cpu}");
}

#[test]
fn a_missing_proc_is_an_error_not_a_panic() {
    let root = tempfile::tempdir().unwrap();

    let error = ProcMachineSource::new(root.path()).read().unwrap_err();

    assert!(
        error.0.contains("proc/meminfo") || error.0.contains("proc/stat"),
        "{error}"
    );
}
