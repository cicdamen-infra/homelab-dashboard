//! Seam 2: the real libvirt source, running a fake `virsh` that prints recorded `virsh -r domstats --raw` output
//! (`tests/fixtures/libvirt/`, from `homelab`) and records how it was called. Expected values are worked out in
//! `tests/fixtures/libvirt/README.md`.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use homelab_dashboard::clock::ManualClock;
use homelab_dashboard::sources::{LibvirtSource, VirshLibvirtSource, Vm, VmState};
use jiff::SignedDuration;
use tempfile::TempDir;

const KIB: u64 = 1024;
const MIB: f64 = 1024.0 * 1024.0;
const SOCKET: &str = "/var/run/libvirt/libvirt-sock-ro";

fn recorded_domstats() -> String {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/libvirt/domstats.txt"),
    )
    .unwrap()
}

/// The recording 10 seconds later, built by the test: `haos` used 5 s of CPU time across its 2 vCPUs (25%), read
/// 20 MiB and wrote 10 MiB (2 and 1 MiB/s), and received 5 MiB and sent 1 MiB (512 and 102.4 KiB/s).
fn ten_seconds_later() -> String {
    let bump = |text: String, key: &str, by: u64| {
        let prefix = format!("  {key}=");
        text.lines()
            .map(|line| match line.strip_prefix(&prefix) {
                Some(value) => format!("{prefix}{}", value.parse::<u64>().unwrap() + by),
                None => line.to_string(),
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let mut text = recorded_domstats();
    for (key, by) in [
        ("cpu.time", 5_000_000_000),
        ("block.0.rd.bytes", 20 * 1024 * 1024),
        ("block.0.wr.bytes", 10 * 1024 * 1024),
        ("net.0.rx.bytes", 5 * 1024 * 1024),
        ("net.0.tx.bytes", 1024 * 1024),
    ] {
        text = bump(text, key, by);
    }
    text
}

/// A fake `virsh` in a temporary folder: it appends its arguments to `calls`, one call per line, then behaves as
/// `body` says (by default, prints `domstats`).
struct FakeVirsh {
    dir: TempDir,
}

impl FakeVirsh {
    fn new() -> Self {
        Self::with_body("cat \"$(dirname \"$0\")/domstats\"")
    }

    fn with_body(body: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("virsh");
        fs::write(
            &script,
            format!("#!/bin/sh\necho \"$*\" >> \"$(dirname \"$0\")/calls\"\n{body}\n"),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        Self { dir }
    }

    fn path(&self) -> PathBuf {
        self.dir.path().join("virsh")
    }

    fn prints(&self, domstats: &str) {
        fs::write(self.dir.path().join("domstats"), domstats).unwrap();
    }

    fn calls(&self) -> Vec<String> {
        fs::read_to_string(self.dir.path().join("calls"))
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect()
    }
}

struct Setup {
    virsh: FakeVirsh,
    clock: Arc<ManualClock>,
    source: VirshLibvirtSource,
}

fn setup() -> Setup {
    let virsh = FakeVirsh::new();
    virsh.prints(&recorded_domstats());
    let clock = Arc::new(ManualClock::new("2026-12-12T18:00:00Z".parse().unwrap()));
    let source = VirshLibvirtSource::new(virsh.path(), SOCKET, clock.clone()).unwrap();
    Setup {
        virsh,
        clock,
        source,
    }
}

fn only_vm(vms: Vec<Vm>) -> Vm {
    assert_eq!(vms.len(), 1, "{vms:?}");
    vms.into_iter().next().unwrap()
}

#[test]
fn the_recording_maps_to_haos_running_with_its_memory() {
    let s = setup();

    let haos = only_vm(s.source.read().unwrap());

    assert_eq!(haos.name, "haos");
    assert_eq!(haos.state, VmState::Running);
    let usage = haos.usage.expect("a running VM has Usage");
    assert_eq!(usage.vcpus, 2);
    assert_eq!(usage.memory_used_bytes, Some(1_390_404 * KIB));
    assert_eq!(usage.memory_total_bytes, Some(2_097_152 * KIB));
}

#[test]
fn the_first_read_has_no_cpu_or_throughput_because_there_is_nothing_to_compare_with() {
    let s = setup();

    let usage = only_vm(s.source.read().unwrap()).usage.unwrap();

    assert_eq!(usage.cpu_percent, None);
    assert_eq!(usage.disk, None);
    assert_eq!(usage.network, None);
}

#[test]
fn cpu_and_throughput_come_from_the_difference_between_two_reads() {
    let s = setup();
    s.source.read().unwrap();
    s.clock.advance(SignedDuration::from_secs(10));
    s.virsh.prints(&ten_seconds_later());

    let usage = only_vm(s.source.read().unwrap()).usage.unwrap();

    let close = |a: f64, b: f64| (a - b).abs() < 1e-6;
    let cpu = usage.cpu_percent.unwrap();
    assert!(close(cpu, 25.0), "CPU {cpu}");
    let disk = usage.disk.unwrap();
    assert!(close(disk.read_bytes_per_second, 2.0 * MIB), "{disk:?}");
    assert!(close(disk.write_bytes_per_second, 1.0 * MIB), "{disk:?}");
    let network = usage.network.unwrap();
    assert!(close(network.in_bytes_per_second, 0.5 * MIB), "{network:?}");
    assert!(
        close(network.out_bytes_per_second, 0.1 * MIB),
        "{network:?}"
    );
}

#[test]
fn counters_that_went_backwards_give_no_rates_instead_of_nonsense() {
    let s = setup();
    s.virsh.prints(&ten_seconds_later());
    s.source.read().unwrap();
    s.clock.advance(SignedDuration::from_secs(10));
    s.virsh.prints(&recorded_domstats());

    let usage = only_vm(s.source.read().unwrap()).usage.unwrap();

    assert_eq!(usage.cpu_percent, None);
    assert_eq!(usage.disk, None);
    assert_eq!(usage.network, None);
}

#[test]
fn a_shut_off_vm_is_listed_with_its_state_and_no_usage() {
    let s = setup();
    s.virsh.prints(&format!(
        "{}Domain: 'old-vm'\n  state.state=5\n  state.reason=1\n\n",
        recorded_domstats()
    ));

    let vms = s.source.read().unwrap();

    let names: Vec<_> = vms.iter().map(|vm| vm.name.as_str()).collect();
    assert_eq!(names, ["haos", "old-vm"]);
    assert_eq!(vms[1].state, VmState::ShutOff);
    assert_eq!(vms[1].usage, None);
}

#[test]
fn every_call_is_read_only_through_the_read_only_socket() {
    let s = setup();
    s.source.read().unwrap();
    s.source.read().unwrap();

    let calls = s.virsh.calls();

    assert_eq!(calls.len(), 2);
    for call in calls {
        assert_eq!(
            call,
            format!(
                "--readonly --connect qemu+unix:///system?socket={SOCKET} domstats --raw --nowait"
            )
        );
    }
}

#[test]
fn a_socket_that_is_not_libvirts_read_only_one_is_refused() {
    let virsh = FakeVirsh::new();
    let clock = Arc::new(ManualClock::new("2026-12-12T18:00:00Z".parse().unwrap()));

    for socket in [
        "/var/run/libvirt/libvirt-sock",
        "/var/run/libvirt/virtqemud-sock",
        "/var/run/libvirt/libvirt-sock-ro/../libvirt-sock",
        "/tmp/libvirt-sock-ro?x",
    ] {
        let source = VirshLibvirtSource::new(virsh.path(), socket, clock.clone());
        assert!(source.is_err(), "{socket} accepted");
    }
    assert!(virsh.calls().is_empty());
}

#[test]
fn a_hung_libvirt_fails_the_read_after_the_timeout() {
    let virsh = FakeVirsh::with_body("sleep 30");
    let clock = Arc::new(ManualClock::new("2026-12-12T18:00:00Z".parse().unwrap()));
    let source = VirshLibvirtSource::new(virsh.path(), SOCKET, clock)
        .unwrap()
        .with_timeout(Duration::from_millis(300));

    let started = Instant::now();
    let error = source.read().unwrap_err();

    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert!(error.0.contains("timed out"), "{error}");
}

#[test]
fn virsh_failing_is_an_error_with_its_message() {
    let virsh =
        FakeVirsh::with_body("echo 'error: failed to connect to the hypervisor' >&2; exit 1");
    let clock = Arc::new(ManualClock::new("2026-12-12T18:00:00Z".parse().unwrap()));
    let source = VirshLibvirtSource::new(virsh.path(), SOCKET, clock).unwrap();

    let error = source.read().unwrap_err();

    assert!(
        error.0.contains("failed to connect to the hypervisor"),
        "{error}"
    );
}

#[test]
fn a_missing_virsh_is_an_error_not_a_panic() {
    let clock = Arc::new(ManualClock::new("2026-12-12T18:00:00Z".parse().unwrap()));
    let source = VirshLibvirtSource::new("/nonexistent/virsh", SOCKET, clock).unwrap();

    assert!(source.read().is_err());
}
