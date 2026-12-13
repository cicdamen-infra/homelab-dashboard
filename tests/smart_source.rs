//! Smoke tests of the real SMART source: it reads the file the host's SMART export writes (`smartctl -j -a`
//! output), here the owner's recorded output (`tests/fixtures/smart/README.md`) copied into a temporary folder.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use homelab_dashboard::clock::ManualClock;
use homelab_dashboard::sources::{
    ErrorCounter, SMART_STALE_AFTER, SelfAssessment, SmartFileSource, SmartSource,
};
use jiff::{SignedDuration, Timestamp};
use tempfile::TempDir;

fn recorded_output() -> String {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/smart/smartctl.json"),
    )
    .unwrap()
}

/// The time the tests' clock shows.
fn now() -> Timestamp {
    "2026-12-13T19:00:00Z".parse().unwrap()
}

/// A folder like the host's SMART export folder, with `contents` as its file, last written `age` before [`now`].
struct Export {
    _dir: TempDir,
    file: PathBuf,
}

fn export(contents: &str, age: SignedDuration) -> Export {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("smartctl.json");
    fs::write(&file, contents).unwrap();
    let written =
        SystemTime::UNIX_EPOCH + Duration::from_millis((now() - age).as_millisecond() as u64);
    File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(written)
        .unwrap();
    Export { _dir: dir, file }
}

fn source(file: &Path) -> SmartFileSource {
    SmartFileSource::new(file, Arc::new(ManualClock::new(now())))
}

#[test]
fn reads_the_owners_drive_from_the_exported_smartctl_output() {
    let export = export(&recorded_output(), SignedDuration::from_mins(2));

    let health = source(&export.file).read().unwrap();

    assert_eq!(health.self_assessment, SelfAssessment::Passed);
    assert_eq!(health.temperature_celsius, Some(47.0));
    assert_eq!(health.power_on_hours, Some(15468.0));
    assert_eq!(health.remaining_life_percent, Some(100.0));
    let counters: Vec<(u8, u64)> = health
        .error_counters
        .iter()
        .map(|c: &ErrorCounter| (c.attribute, c.count))
        .collect();
    assert_eq!(
        counters,
        [
            (5, 0),
            (197, 0),
            (198, 0),
            (175, 0),
            (176, 0),
            (181, 0),
            (182, 0),
            (199, 0)
        ]
    );
    // The reading is from when the host wrote the file, not from when the dashboard read it.
    assert_eq!(
        health.read_at,
        "2026-12-13T18:58:00Z".parse::<Timestamp>().unwrap()
    );
}

#[test]
fn a_file_older_than_15_minutes_is_unavailable_with_when_it_was_last_updated() {
    assert_eq!(SMART_STALE_AFTER, SignedDuration::from_mins(15));
    let export = export(&recorded_output(), SignedDuration::from_mins(16));

    let error = source(&export.file).read().unwrap_err();

    assert_eq!(error.0, "not updated since 2026-12-13T18:44:00Z");
}

#[test]
fn a_file_exactly_15_minutes_old_is_still_read() {
    let export = export(&recorded_output(), SignedDuration::from_mins(15));

    assert!(source(&export.file).read().is_ok());
}

#[test]
fn a_missing_file_is_unavailable_with_a_hint_that_the_host_export_is_not_installed() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("smartctl.json");

    let error = source(&file).read().unwrap_err();

    assert!(error.0.contains("no SMART export"), "{error}");
    assert!(error.0.contains("install-smart-export.sh"), "{error}");
}

#[test]
fn a_failing_drive_is_read_as_failed_not_as_an_error() {
    // smartctl sets bit 3 of its exit status when the drive says it is failing; the output is still complete.
    let failing = recorded_output()
        .replace(r#""passed": true"#, r#""passed": false"#)
        .replace(r#""exit_status": 0"#, r#""exit_status": 8"#);
    let export = export(&failing, SignedDuration::from_mins(1));

    let health = source(&export.file).read().unwrap();

    assert_eq!(health.self_assessment, SelfAssessment::Failed);
    assert_eq!(health.temperature_celsius, Some(47.0));
}

#[test]
fn informational_exit_bits_still_give_a_reading() {
    // Bits 5 to 7: an attribute was past its threshold once, or the error or self-test log has entries.
    let noted = recorded_output().replace(r#""exit_status": 0"#, r#""exit_status": 224"#);
    let export = export(&noted, SignedDuration::from_mins(1));

    let health = source(&export.file).read().unwrap();

    assert_eq!(health.self_assessment, SelfAssessment::Passed);
}

#[test]
fn a_device_smartctl_could_not_open_is_an_error_with_smartctls_reason() {
    let export = export(
        r#"{"smartctl": {"messages": [{"string": "Smartctl open device: /dev/sda failed: Permission denied", "severity": "error"}], "exit_status": 2}}"#,
        SignedDuration::from_mins(1),
    );

    let error = source(&export.file).read().unwrap_err();

    assert!(
        error.0.contains("/dev/sda failed: Permission denied"),
        "{error}"
    );
}

#[test]
fn output_without_a_self_assessment_is_an_error() {
    // Bit 2: a SMART command failed, so the output may lack what the dashboard needs.
    let export = export(
        r#"{"smartctl": {"exit_status": 4}, "ata_smart_attributes": {"table": []}}"#,
        SignedDuration::from_mins(1),
    );

    let error = source(&export.file).read().unwrap_err();

    assert!(error.0.contains("self-assessment"), "{error}");
}

#[test]
fn a_file_that_is_not_json_is_an_error() {
    let export = export(
        "Smartctl: command not found\n",
        SignedDuration::from_mins(1),
    );

    let error = source(&export.file).read().unwrap_err();

    assert!(error.0.contains("not JSON"), "{error}");
}
