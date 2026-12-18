//! Storage on the overview (#9): filesystems with the 80% and 90% thresholds, unallocated space, what fills `/`
//! measured on its own slow cadence, and the 7-day chart of root filesystem usage.

mod support;

use std::time::Duration;

use axum::http::StatusCode;
use homelab_dashboard::sources::{SourceError, StorageSpace};
use jiff::SignedDuration;
use support::*;

/// The overview after one round with `/` at `percent` full.
async fn overview_with_root_at(percent: u64) -> String {
    let h = harness();
    let mut space = storage_space();
    // Tenths of a percent of 1000 bytes, so 79.9% is exactly 799 of 1000.
    space.filesystems[0] = filesystem("/", percent, 1000);
    h.storage.set_space(Ok(space));
    h.app.collect_once().await;
    get(&h.app, "/").await.1
}

#[tokio::test]
async fn filesystems_and_unallocated_space_show_in_storage_with_sparklines_and_json_series() {
    let h = harness();
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    let expected = [
        ("/ full", "40.0%", "fs_root_used_percent", "percent"),
        ("/ used", "40.0 GiB", "fs_root_used_bytes", "bytes"),
        ("/ free", "60.0 GiB", "fs_root_free_bytes", "bytes"),
        ("/ total", "100.0 GiB", "fs_root_total_bytes", "bytes"),
        ("/boot full", "25.0%", "fs_boot_used_percent", "percent"),
        ("/boot total", "2.0 GiB", "fs_boot_total_bytes", "bytes"),
        (
            "/boot/efi full",
            "1.0%",
            "fs_boot_efi_used_percent",
            "percent",
        ),
        (
            "/boot/efi free",
            "1.0 GiB",
            "fs_boot_efi_free_bytes",
            "bytes",
        ),
        (
            "Unallocated disk space",
            "348.0 GiB",
            "disk_unallocated_bytes",
            "bytes",
        ),
    ];
    for (label, value, metric, unit) in expected {
        let series =
            assert_machine_series_shown(&h.app, &page, ("Storage", label, value, metric)).await;
        assert_eq!(series["unit"], unit, "{metric}");
    }
}

#[tokio::test]
async fn a_filesystem_below_80_percent_full_is_normal() {
    let page = overview_with_root_at(799).await;
    let shown = sparkline(&page, "/ full").unwrap();
    assert_eq!(
        (shown.value.as_str(), shown.level.as_str()),
        ("79.9%", "normal")
    );
}

#[tokio::test]
async fn a_filesystem_turns_amber_at_80_percent_full() {
    let page = overview_with_root_at(800).await;
    let shown = sparkline(&page, "/ full").unwrap();
    assert_eq!(
        (shown.value.as_str(), shown.level.as_str()),
        ("80.0%", "amber")
    );
}

#[tokio::test]
async fn a_filesystem_is_still_amber_just_below_90_percent_full() {
    let page = overview_with_root_at(899).await;
    let shown = sparkline(&page, "/ full").unwrap();
    assert_eq!(
        (shown.value.as_str(), shown.level.as_str()),
        ("89.9%", "amber")
    );
}

#[tokio::test]
async fn a_filesystem_turns_red_at_90_percent_full() {
    let page = overview_with_root_at(900).await;
    let shown = sparkline(&page, "/ full").unwrap();
    assert_eq!(
        (shown.value.as_str(), shown.level.as_str()),
        ("90.0%", "red")
    );
}

#[tokio::test]
async fn each_filesystem_has_its_own_level() {
    let h = harness();
    let mut space = storage_space();
    space.filesystems[2] = filesystem("/boot/efi", 95, 100);
    h.storage.set_space(Ok(space));
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    let storage = section(&page, "Storage").unwrap();
    assert_eq!(sparkline(storage, "/boot/efi full").unwrap().level, "red");
    assert_eq!(sparkline(storage, "/boot full").unwrap().level, "normal");
    assert_eq!(sparkline(storage, "/ full").unwrap().level, "normal");
    assert_eq!(sparkline(storage, "/ used").unwrap().level, "normal");
}

#[tokio::test]
async fn what_fills_root_shows_once_measured() {
    let h = harness();
    h.app.collect_once().await;
    let (_, before) = get(&h.app, "/").await;
    assert!(section(&before, "What fills /").is_none(), "{before}");

    h.app.run_slow_measurements_once().await;
    h.clock.advance(SignedDuration::from_secs(10));
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    let fills = section(&page, "What fills /").unwrap_or_else(|| panic!("{page}"));
    assert!(fills.contains("every hour"), "{fills}");
    let expected = [
        ("Container images", "19.0 GiB", "root_images_bytes"),
        ("Volumes", "2.0 GiB", "root_volumes_bytes"),
        ("Logs", "0.5 GiB", "root_logs_bytes"),
        ("Other", "18.5 GiB", "root_other_bytes"),
    ];
    for (label, value, metric) in expected {
        assert_machine_series_shown(&h.app, &page, ("What fills /", label, value, metric)).await;
    }
}

#[tokio::test]
async fn a_slow_measurement_never_delays_a_collector_round() {
    let h = harness();
    let release = h.storage.hold_breakdown();
    let measuring = tokio::spawn({
        let app = h.app.clone();
        async move { app.run_slow_measurements_once().await }
    });

    // The walk is still held up: rounds go on, with everything but what fills /.
    for _ in 0..3 {
        tokio::time::timeout(Duration::from_secs(5), h.app.collect_once())
            .await
            .expect("a round waited for the slow measurement");
        h.clock.advance(SignedDuration::from_secs(10));
    }
    let (status, health) = get(&h.app, "/health").await;
    assert_eq!((status, health.as_str()), (StatusCode::OK, "ok"));
    let (_, page) = get(&h.app, "/").await;
    assert_eq!(sparkline(&page, "/ full").unwrap().value, "40.0%");
    assert!(section(&page, "What fills /").is_none(), "{page}");
    assert!(!measuring.is_finished());

    release.send(()).unwrap();
    measuring.await.unwrap();
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;
    assert_eq!(
        sparkline(&page, "Container images").unwrap().value,
        "19.0 GiB"
    );
}

#[tokio::test]
async fn the_last_measurement_shows_in_every_round_until_the_next() {
    let h = harness();
    h.app.run_slow_measurements_once().await;
    for _ in 0..30 {
        h.app.collect_once().await;
        h.clock.advance(SignedDuration::from_secs(10));
    }
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    assert_eq!(sparkline(&page, "Logs").unwrap().value, "0.5 GiB");
}

#[tokio::test]
async fn a_measurement_too_old_to_trust_shows_unavailable_instead() {
    let h = harness();
    h.app.run_slow_measurements_once().await;
    h.app.collect_once().await;
    h.clock
        .advance(SignedDuration::from_hours(3) + SignedDuration::from_mins(1));
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    let fills = section(&page, "What fills /").unwrap_or_else(|| panic!("{page}"));
    assert!(
        fills.contains("What fills / unavailable: not measured since 2026-12-12T18:00:00Z"),
        "{fills}"
    );
    assert_eq!(sparkline(fills, "Logs").unwrap().value, "–");
}

#[tokio::test]
async fn a_failed_measurement_shows_unavailable_only_for_what_fills_root() {
    let h = harness();
    h.storage
        .set_breakdown(Err(SourceError("cannot statfs /host: <gone>".into())));
    h.app.run_slow_measurements_once().await;
    h.app.collect_once().await;
    let (status, page) = get(&h.app, "/").await;

    assert_eq!(status, StatusCode::OK);
    let fills = section(&page, "What fills /").unwrap_or_else(|| panic!("{page}"));
    assert!(
        fills.contains("cannot statfs /host: &lt;gone&gt;"),
        "{fills}"
    );
    assert_eq!(page.matches(r#"class="unavailable""#).count(), 1, "{page}");
    assert_eq!(sparkline(&page, "/ full").unwrap().value, "40.0%");
}

#[tokio::test]
async fn unreadable_filesystems_show_unavailable_only_for_storage() {
    let h = harness();
    h.storage
        .set_space(Err(SourceError("cannot statfs /host: denied".into())));
    h.app.collect_once().await;
    let (status, page) = get(&h.app, "/").await;

    assert_eq!(status, StatusCode::OK);
    let storage = section(&page, "Storage").unwrap_or_else(|| panic!("{page}"));
    assert!(
        storage.contains("Storage unavailable: cannot statfs /host: denied"),
        "{storage}"
    );
    assert_eq!(page.matches(r#"class="unavailable""#).count(), 1, "{page}");
    assert_eq!(sparkline(&page, "CPU package").unwrap().value, "52.0 °C");
}

#[tokio::test]
async fn unreadable_unallocated_space_says_why_and_keeps_the_filesystems() {
    let h = harness();
    h.storage.set_space(Ok(StorageSpace {
        unallocated_bytes: Err(SourceError("cannot read sys/block/sda/sda3/size".into())),
        ..storage_space()
    }));
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    let storage = section(&page, "Storage").unwrap();
    assert!(
        storage.contains("unallocated disk space: cannot read sys/block/sda/sda3/size"),
        "{storage}"
    );
    assert!(
        sparkline(storage, "Unallocated disk space").is_none(),
        "{storage}"
    );
    assert_eq!(sparkline(storage, "/ full").unwrap().value, "40.0%");
}

#[tokio::test]
async fn the_overview_charts_root_filesystem_usage_over_7_days() {
    let h = harness();
    let mut space = storage_space();
    space.filesystems[0] = filesystem("/", 300, 1000);
    h.storage.set_space(Ok(space.clone()));
    h.app.collect_once().await;
    h.clock.advance(SignedDuration::from_hours(6 * 24));
    space.filesystems[0] = filesystem("/", 500, 1000);
    h.storage.set_space(Ok(space));
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    let storage = section(&page, "Storage").unwrap();
    let chart = week_chart(storage, "/ full, 7 days").unwrap_or_else(|| panic!("{storage}"));
    assert!(
        chart.starts_with("/api/series/machine/fs_root_used_percent?"),
        "{chart}"
    );
    let (status, series) = get_json(&h.app, &chart).await;
    assert_eq!(status, StatusCode::OK);
    let values: Vec<f64> = series["v"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    assert_eq!(
        values,
        [30.0, 50.0],
        "both the 6-day-old and the latest point"
    );
}

/// Where the 7-day chart captioned `caption` on `page` gets its data, unescaped.
fn week_chart(page: &str, caption: &str) -> Option<String> {
    let figure = page
        .split("<figure class=\"week-chart\">")
        .skip(1)
        .map(|f| f.split("</figure>").next().unwrap())
        .find(|f| f.contains(&format!("<figcaption>{caption}</figcaption>")))?;
    let src = figure.split("data-src=\"").nth(1)?.split('"').next()?;
    Some(src.replace("&amp;", "&"))
}
