//! Temperature and Power Estimate on the overview (#8): values with sparklines, the CPU temperature thresholds, and
//! each failing on its own.

mod support;

use axum::http::StatusCode;
use homelab_dashboard::sources::SourceError;
use support::*;

/// The overview after one round with the CPU package at `package_celsius`.
async fn overview_with_package_at(package_celsius: f64) -> String {
    let h = harness();
    let mut reading = reading(Some(10.0), 11 * GIB, 7 * GIB);
    reading.temperature = Ok(temperature(package_celsius));
    h.machine.set(Ok(reading));
    h.app.collect_once().await;
    get(&h.app, "/").await.1
}

#[tokio::test]
async fn temperatures_and_power_show_in_their_sections_with_sparklines_and_json_series() {
    let h = harness();
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    let expected = [
        (
            "Temperature",
            "CPU package",
            "52.0 °C",
            "cpu_temperature_package_celsius",
            "celsius",
        ),
        (
            "Temperature",
            "Core 0",
            "45.0 °C",
            "cpu_temperature_core_0_celsius",
            "celsius",
        ),
        (
            "Temperature",
            "Core 3",
            "48.0 °C",
            "cpu_temperature_core_3_celsius",
            "celsius",
        ),
        (
            "Power Estimate",
            "Package",
            "6.4 W",
            "power_package_watts",
            "watts",
        ),
        (
            "Power Estimate",
            "Core",
            "3.5 W",
            "power_core_watts",
            "watts",
        ),
        (
            "Power Estimate",
            "Uncore",
            "1.8 W",
            "power_uncore_watts",
            "watts",
        ),
    ];
    for (heading, label, value, metric, unit) in expected {
        let section =
            section(&page, heading).unwrap_or_else(|| panic!("no {heading} section: {page}"));
        let shown = sparkline(section, label)
            .unwrap_or_else(|| panic!("no sparkline {label:?} in {heading}: {section}"));
        assert_eq!(shown.value, value, "{label}");
        assert!(
            shown
                .src
                .starts_with(&format!("/api/series/machine/{metric}?")),
            "{label}: {}",
            shown.src
        );
        let (status, series) = get_json(&h.app, &shown.src).await;
        assert_eq!(status, StatusCode::OK, "{metric}");
        assert_eq!(series["unit"], unit, "{metric}");
        assert_eq!(series["v"].as_array().unwrap().len(), 1, "{metric}");
    }
}

#[tokio::test]
async fn the_power_estimate_is_labelled_as_the_cpu_package_not_wall_power() {
    let h = harness();
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    let section = section(&page, "Power Estimate").unwrap_or_else(|| panic!("{page}"));
    assert!(
        section.contains("Estimate of the CPU package") && section.contains("not wall power"),
        "{section}"
    );
}

#[tokio::test]
async fn cpu_temperature_below_80_is_normal() {
    let page = overview_with_package_at(79.9).await;
    assert_eq!(sparkline(&page, "CPU package").unwrap().level, "normal");
}

#[tokio::test]
async fn cpu_temperature_turns_amber_at_80() {
    let page = overview_with_package_at(80.0).await;
    assert_eq!(sparkline(&page, "CPU package").unwrap().level, "amber");
}

#[tokio::test]
async fn cpu_temperature_is_still_amber_just_below_90() {
    let page = overview_with_package_at(89.9).await;
    assert_eq!(sparkline(&page, "CPU package").unwrap().level, "amber");
}

#[tokio::test]
async fn cpu_temperature_turns_red_at_90() {
    let page = overview_with_package_at(90.0).await;
    assert_eq!(sparkline(&page, "CPU package").unwrap().level, "red");
}

#[tokio::test]
async fn each_core_temperature_has_its_own_level() {
    let h = harness();
    let mut reading = reading(Some(10.0), 11 * GIB, 7 * GIB);
    let mut hot = temperature(70.0);
    hot.cores[2].celsius = 91.0;
    reading.temperature = Ok(hot);
    h.machine.set(Ok(reading));
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    let temperatures = section(&page, "Temperature").unwrap();
    assert_eq!(sparkline(temperatures, "Core 2").unwrap().level, "red");
    assert_eq!(sparkline(temperatures, "Core 1").unwrap().level, "normal");
    assert_eq!(
        sparkline(temperatures, "CPU package").unwrap().level,
        "normal"
    );
}

#[tokio::test]
async fn values_without_thresholds_are_normal() {
    let h = harness();
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    assert_eq!(sparkline(&page, "Package").unwrap().level, "normal");
    assert_eq!(sparkline(&page, "CPU").unwrap().level, "normal");
}

#[tokio::test]
async fn unreadable_power_shows_unavailable_only_for_the_power_estimate() {
    let h = harness();
    let mut reading = reading(Some(10.0), 11 * GIB, 7 * GIB);
    reading.power = Err(SourceError(
        "cannot read intel-rapl:0/energy_uj: <permission denied>".into(),
    ));
    h.machine.set(Ok(reading));
    h.app.collect_once().await;
    let (status, page) = get(&h.app, "/").await;

    assert_eq!(status, StatusCode::OK);
    let power = section(&page, "Power Estimate").unwrap_or_else(|| panic!("{page}"));
    assert!(power.contains(r#"class="unavailable""#), "{power}");
    assert!(
        power.contains("cannot read intel-rapl:0/energy_uj: &lt;permission denied&gt;"),
        "reason missing or unescaped: {power}"
    );
    assert!(power.contains("not wall power"), "{power}");
    assert_eq!(
        page.matches(r#"class="unavailable""#).count(),
        1,
        "more than the Power Estimate unavailable: {page}"
    );
    assert_eq!(sparkline(&page, "CPU package").unwrap().value, "52.0 °C");
    assert_eq!(sparkline(&page, "Core 0").unwrap().value, "11.0%");
    assert_eq!(sparkline(&page, "br0 in").unwrap().value, "1.5 MiB/s");
}

#[tokio::test]
async fn unreadable_temperature_shows_unavailable_only_for_temperature() {
    let h = harness();
    let mut reading = reading(Some(10.0), 11 * GIB, 7 * GIB);
    reading.temperature = Err(SourceError("no coretemp hwmon".into()));
    h.machine.set(Ok(reading));
    h.app.collect_once().await;
    let (status, page) = get(&h.app, "/").await;

    assert_eq!(status, StatusCode::OK);
    let temperatures = section(&page, "Temperature").unwrap_or_else(|| panic!("{page}"));
    assert!(
        temperatures.contains(r#"class="unavailable""#),
        "{temperatures}"
    );
    assert!(temperatures.contains("no coretemp hwmon"), "{temperatures}");
    assert_eq!(page.matches(r#"class="unavailable""#).count(), 1, "{page}");
    assert_eq!(sparkline(&page, "Package").unwrap().value, "6.4 W");
    assert_eq!(sparkline(&page, "Swap used").unwrap().value, "0.5 GiB");
}

#[tokio::test]
async fn a_power_estimate_that_recovers_is_no_longer_unavailable() {
    let h = harness();
    let mut failing = reading(Some(10.0), 11 * GIB, 7 * GIB);
    failing.power = Err(SourceError("not root".into()));
    h.machine.set(Ok(failing));
    h.app.collect_once().await;

    h.machine.set(Ok(reading(Some(10.0), 11 * GIB, 7 * GIB)));
    h.clock.advance(jiff::SignedDuration::from_secs(10));
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    assert!(!page.contains(r#"class="unavailable""#), "{page}");
    assert_eq!(sparkline(&page, "Package").unwrap().value, "6.4 W");
}

#[tokio::test]
async fn a_failed_power_estimate_leaves_its_old_values_out_of_the_current_ones() {
    let h = harness();
    h.app.collect_once().await;
    let mut failing = reading(Some(10.0), 11 * GIB, 7 * GIB);
    failing.power = Err(SourceError("not root".into()));
    h.machine.set(Ok(failing));
    h.clock.advance(jiff::SignedDuration::from_secs(10));
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    assert_eq!(sparkline(&page, "Package").unwrap().value, "–", "{page}");
}

#[tokio::test]
async fn when_the_whole_machine_fails_only_the_machine_is_unavailable() {
    let h = harness();
    let mut failing = reading(Some(10.0), 11 * GIB, 7 * GIB);
    failing.power = Err(SourceError("not root".into()));
    h.machine.set(Ok(failing));
    h.app.collect_once().await;
    h.machine
        .set(Err(SourceError("cannot read /proc/stat".into())));
    h.clock.advance(jiff::SignedDuration::from_secs(10));
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    assert_eq!(page.matches(r#"class="unavailable""#).count(), 1, "{page}");
    assert!(
        page.contains("Machine unavailable: cannot read /proc/stat"),
        "{page}"
    );
    assert!(!page.contains("not root"), "stale reason shown: {page}");
}
