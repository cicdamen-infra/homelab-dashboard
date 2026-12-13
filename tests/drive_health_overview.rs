//! Drive Health and the SSD's Temperature on the overview (#10): values with sparklines, the self-assessment, the
//! remaining-life and error-counter thresholds, and SMART failing on its own.

mod support;

use axum::http::StatusCode;
use std::sync::Arc;

use homelab_dashboard::sources::{DriveHealth, SelfAssessment, SmartFileSource, SourceError};
use jiff::SignedDuration;
use support::*;

/// The overview after one round in which the SSD reported `health`.
async fn overview_with(health: DriveHealth) -> String {
    let h = harness();
    h.smart.set(Ok(health));
    h.app.collect_once().await;
    get(&h.app, "/").await.1
}

/// The self-assessment as shown in the Drive Health section: its text and its level.
fn self_assessment(page: &str) -> Option<(String, String)> {
    let drive = section(page, "Drive Health")?;
    let shown = drive.split("<p class=\"self-assessment\">").nth(1)?;
    let level = shown.split("data-level=\"").nth(1)?.split('"').next()?;
    let text = shown.split_once("data-level=")?.1.split_once('>')?.1;
    Some((level.into(), text.split('<').next()?.into()))
}

#[tokio::test]
async fn drive_health_and_the_ssd_temperature_show_with_sparklines_and_json_series() {
    let h = harness();
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    let expected = [
        (
            "Temperature",
            "SSD",
            "41.0 °C",
            "ssd_temperature_celsius",
            "celsius",
        ),
        (
            "Drive Health",
            "Power-on hours",
            "15468 h",
            "ssd_power_on_hours",
            "hours",
        ),
        (
            "Drive Health",
            "Remaining life (vendor attribute, unverified)",
            "100.0%",
            "ssd_remaining_life_percent",
            "percent",
        ),
        (
            "Drive Health",
            "Reallocated sectors",
            "0",
            "ssd_error_counter_5",
            "count",
        ),
        (
            "Drive Health",
            "Pending sectors",
            "0",
            "ssd_error_counter_197",
            "count",
        ),
        (
            "Drive Health",
            "Uncorrectable sectors",
            "0",
            "ssd_error_counter_198",
            "count",
        ),
        (
            "Drive Health",
            "Program failures (chip)",
            "0",
            "ssd_error_counter_175",
            "count",
        ),
        (
            "Drive Health",
            "Erase failures (chip)",
            "0",
            "ssd_error_counter_176",
            "count",
        ),
        (
            "Drive Health",
            "Program failures (total)",
            "0",
            "ssd_error_counter_181",
            "count",
        ),
        (
            "Drive Health",
            "Erase failures (total)",
            "0",
            "ssd_error_counter_182",
            "count",
        ),
        (
            "Drive Health",
            "CRC errors",
            "0",
            "ssd_error_counter_199",
            "count",
        ),
    ];
    for (heading, label, value, metric, unit) in expected {
        let series =
            assert_machine_series_shown(&h.app, &page, (heading, label, value, metric)).await;
        assert_eq!(series["unit"], unit, "{metric}");
    }
}

#[tokio::test]
async fn a_passed_self_assessment_shows_normal() {
    let page = overview_with(drive_health()).await;
    assert_eq!(
        self_assessment(&page),
        Some(("normal".into(), "PASSED".into())),
        "{page}"
    );
}

#[tokio::test]
async fn a_failed_self_assessment_shows_red() {
    let mut health = drive_health();
    health.self_assessment = SelfAssessment::Failed;
    let page = overview_with(health).await;
    assert_eq!(
        self_assessment(&page),
        Some(("red".into(), "FAILED".into())),
        "{page}"
    );
}

/// The level of the remaining life shown after a round with it at `percent`.
async fn remaining_life_level_at(percent: f64) -> String {
    let mut health = drive_health();
    health.remaining_life_percent = Some(percent);
    let page = overview_with(health).await;
    sparkline(&page, "Remaining life (vendor attribute, unverified)")
        .unwrap_or_else(|| panic!("{page}"))
        .level
}

#[tokio::test]
async fn remaining_life_above_30_is_normal() {
    assert_eq!(remaining_life_level_at(31.0).await, "normal");
}

#[tokio::test]
async fn remaining_life_turns_amber_at_30() {
    assert_eq!(remaining_life_level_at(30.0).await, "amber");
}

#[tokio::test]
async fn remaining_life_is_still_amber_at_11() {
    assert_eq!(remaining_life_level_at(11.0).await, "amber");
}

#[tokio::test]
async fn remaining_life_turns_red_at_10() {
    assert_eq!(remaining_life_level_at(10.0).await, "red");
}

#[tokio::test]
async fn any_error_counter_above_0_shows_red_and_the_others_stay_normal() {
    for (i, counter) in drive_health().error_counters.iter().enumerate() {
        let mut health = drive_health();
        health.error_counters[i].count = 1;
        let page = overview_with(health).await;

        let drive = section(&page, "Drive Health").unwrap_or_else(|| panic!("{page}"));
        for other in &drive_health().error_counters {
            let level = sparkline(drive, other.label())
                .unwrap_or_else(|| panic!("no {}: {drive}", other.label()))
                .level;
            let expected = if other.attribute == counter.attribute {
                "red"
            } else {
                "normal"
            };
            assert_eq!(
                level,
                expected,
                "{} with {} at 1",
                other.label(),
                counter.label()
            );
        }
    }
}

#[tokio::test]
async fn failing_smart_shows_unavailable_only_for_drive_health() {
    let h = harness();
    h.app.collect_once().await;
    h.smart.set(Err(SourceError(
        "Smartctl open device: /dev/sda failed: <Permission denied>".into(),
    )));
    h.clock.advance(jiff::SignedDuration::from_secs(10));
    h.app.collect_once().await;
    let (status, page) = get(&h.app, "/").await;

    assert_eq!(status, StatusCode::OK);
    let drive = section(&page, "Drive Health").unwrap_or_else(|| panic!("{page}"));
    assert!(
        drive.contains("Drive Health unavailable: Smartctl open device: /dev/sda failed: &lt;Permission denied&gt;"),
        "{drive}"
    );
    assert_eq!(page.matches(r#"class="unavailable""#).count(), 1, "{page}");
    // Its old values are not shown as current, and neither is its old self-assessment.
    assert_eq!(sparkline(drive, "Power-on hours").unwrap().value, "–");
    // The SSD's Temperature is outside Drive Health, so it says so itself.
    assert_eq!(sparkline(&page, "SSD").unwrap().value, "unavailable");
    assert_eq!(self_assessment(&page), None, "{drive}");
    // The rest of the Machine renders.
    assert_eq!(sparkline(&page, "CPU package").unwrap().value, "52.0 °C");
    assert_eq!(sparkline(&page, "Package").unwrap().value, "6.4 W");
    assert_eq!(sparkline(&page, "br0 in").unwrap().value, "1.5 MiB/s");
}

#[tokio::test]
async fn smart_failing_from_the_first_round_still_shows_the_drive_health_section() {
    let h = harness();
    h.smart.set(Err(SourceError("no answer within 8s".into())));
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    let drive = section(&page, "Drive Health").unwrap_or_else(|| panic!("{page}"));
    assert!(drive.contains("no answer within 8s"), "{drive}");
    assert_eq!(sparkline(&page, "CPU package").unwrap().value, "52.0 °C");
}

#[tokio::test]
async fn drive_health_stays_available_when_the_rest_of_the_machine_fails() {
    let h = harness();
    h.machine
        .set(Err(SourceError("cannot read /proc/stat".into())));
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    assert!(
        page.contains("Machine unavailable: cannot read /proc/stat"),
        "{page}"
    );
    assert_eq!(page.matches(r#"class="unavailable""#).count(), 1, "{page}");
    assert_eq!(sparkline(&page, "Power-on hours").unwrap().value, "15468 h");
    assert_eq!(
        self_assessment(&page),
        Some(("normal".into(), "PASSED".into()))
    );
}

#[tokio::test]
async fn smart_that_recovers_is_no_longer_unavailable() {
    let h = harness();
    h.smart.set(Err(SourceError("timed out".into())));
    h.app.collect_once().await;
    h.smart.set(Ok(drive_health()));
    h.clock.advance(jiff::SignedDuration::from_secs(10));
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    assert!(!page.contains(r#"class="unavailable""#), "{page}");
    assert_eq!(sparkline(&page, "SSD").unwrap().value, "41.0 °C");
}

/// A harness reading SMART from the real file source, with `contents` as the host's export, written `age` before
/// the harness's clock. Keep the folder: the file lives in it.
fn harness_with_export(contents: &str, age: SignedDuration) -> (Harness, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("smartctl.json");
    std::fs::write(&file, contents).unwrap();
    let written = std::time::SystemTime::UNIX_EPOCH
        + std::time::Duration::from_millis((start() - age).as_millisecond() as u64);
    std::fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(written)
        .unwrap();
    let h = harness_with_smart(|clock| Arc::new(SmartFileSource::new(&file, clock)));
    (h, dir)
}

fn recorded_output() -> String {
    std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/smart/smartctl.json"),
    )
    .unwrap()
}

#[tokio::test]
async fn a_fresh_export_shows_the_recorded_drive() {
    let (h, _dir) = harness_with_export(&recorded_output(), SignedDuration::from_mins(3));
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    assert_eq!(sparkline(&page, "SSD").unwrap().value, "47.0 °C");
    assert_eq!(sparkline(&page, "Power-on hours").unwrap().value, "15468 h");
    assert!(!page.contains(r#"class="unavailable""#), "{page}");
}

#[tokio::test]
async fn an_export_older_than_15_minutes_shows_drive_health_unavailable_since_when() {
    let (h, _dir) = harness_with_export(&recorded_output(), SignedDuration::from_mins(3));
    h.app.collect_once().await;
    // The host stops updating the export; 17 minutes later it is 20 minutes old.
    h.clock.advance(SignedDuration::from_mins(17));
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    let drive = section(&page, "Drive Health").unwrap_or_else(|| panic!("{page}"));
    assert!(
        drive.contains("Drive Health unavailable: not updated since 2026-12-12T17:57:00Z"),
        "{drive}"
    );
    assert_eq!(sparkline(&page, "SSD").unwrap().value, "unavailable");
    assert_eq!(sparkline(&page, "CPU package").unwrap().value, "52.0 °C");
}

#[tokio::test]
async fn a_missing_export_shows_drive_health_unavailable_with_how_to_install_it() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("smartctl.json");
    let h = harness_with_smart(|clock| Arc::new(SmartFileSource::new(&file, clock)));
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    let drive = section(&page, "Drive Health").unwrap_or_else(|| panic!("{page}"));
    assert!(
        drive.contains("Drive Health unavailable: no SMART export"),
        "{drive}"
    );
    assert!(drive.contains("install-smart-export.sh"), "{drive}");
    assert_eq!(sparkline(&page, "CPU package").unwrap().value, "52.0 °C");
}
