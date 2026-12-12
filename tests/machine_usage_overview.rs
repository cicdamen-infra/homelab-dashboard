//! Full Machine Usage on the overview (#7): every value with its sparkline, grouped by section.

mod support;

use axum::http::StatusCode;
use support::*;

/// Every Usage value the overview shows: its section, label, the value as shown, and its Series' metric.
const USAGE: [(&str, &str, &str, &str); 17] = [
    ("CPU", "Core 0", "11.0%", "cpu0_percent"),
    ("CPU", "Core 1", "22.0%", "cpu1_percent"),
    ("CPU", "Core 2", "33.0%", "cpu2_percent"),
    ("CPU", "Core 3", "44.0%", "cpu3_percent"),
    ("CPU", "Load 1 min", "0.42", "load_average_1m"),
    ("CPU", "Load 5 min", "0.73", "load_average_5m"),
    ("CPU", "Load 15 min", "1.05", "load_average_15m"),
    ("CPU", "Uptime", "3d 4h 5m", "uptime_seconds"),
    ("Memory and swap", "Swap used", "0.5 GiB", "swap_used_bytes"),
    (
        "Memory and swap",
        "Swap total",
        "2.0 GiB",
        "swap_total_bytes",
    ),
    (
        "Network",
        "br0 in",
        "1.5 MiB/s",
        "net_br0_in_bytes_per_second",
    ),
    (
        "Network",
        "br0 out",
        "250.0 KiB/s",
        "net_br0_out_bytes_per_second",
    ),
    (
        "Network",
        "tailscale0 in",
        "2.0 KiB/s",
        "net_tailscale0_in_bytes_per_second",
    ),
    (
        "Network",
        "tailscale0 out",
        "512 B/s",
        "net_tailscale0_out_bytes_per_second",
    ),
    (
        "Disk",
        "sda read",
        "3.0 MiB/s",
        "disk_sda_read_bytes_per_second",
    ),
    (
        "Disk",
        "sda write",
        "768.0 KiB/s",
        "disk_sda_write_bytes_per_second",
    ),
    ("CPU", "CPU", "12.5%", "cpu_percent"),
];

#[tokio::test]
async fn every_usage_value_shows_in_its_section_with_a_sparkline_and_a_json_series() {
    let h = harness();
    h.app.collect_once().await;

    let (status, page) = get(&h.app, "/").await;
    assert_eq!(status, StatusCode::OK);

    for (heading, label, value, metric) in USAGE {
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
        assert_eq!(series["label"], label, "{metric}");
        assert_eq!(series["v"].as_array().unwrap().len(), 1, "{metric}");
    }
}

#[tokio::test]
async fn memory_is_grouped_with_swap() {
    let h = harness();
    h.app.collect_once().await;

    let (_, page) = get(&h.app, "/").await;
    let section = section(&page, "Memory and swap").unwrap();

    assert_eq!(sparkline(section, "Memory used").unwrap().value, "4.0 GiB");
}

#[tokio::test]
async fn throughput_series_are_served_in_bytes_per_second() {
    let h = harness();
    h.app.collect_once().await;

    let (_, series) = get_json(&h.app, "/api/series/machine/net_br0_in_bytes_per_second").await;

    assert_eq!(series["unit"], "bytes_per_second");
    assert_eq!(series["v"], serde_json::json!([1_536_000.0]));
}

#[tokio::test]
async fn an_interface_name_becomes_a_safe_metric_key() {
    let h = harness();
    let mut reading = reading(Some(10.0), 11 * GIB, 7 * GIB);
    reading.usage.network = vec![interface("enp1s0.42-Lan", 100.0, 200.0)];
    h.machine.set(Ok(reading));
    h.app.collect_once().await;

    let (_, page) = get(&h.app, "/").await;
    let shown = sparkline(&page, "enp1s0.42-Lan in").unwrap_or_else(|| panic!("{page}"));

    assert!(
        shown
            .src
            .starts_with("/api/series/machine/net_enp1s0_42_lan_in_bytes_per_second?"),
        "{}",
        shown.src
    );
}

#[tokio::test]
async fn values_a_round_lacks_are_left_out() {
    let h = harness();
    let mut reading = reading(None, 11 * GIB, 7 * GIB);
    reading.usage.per_core_cpu_percent = None;
    reading.usage.disk_io = None;
    reading.usage.network = vec![homelab_dashboard::sources::NetworkInterface {
        name: "br0".into(),
        throughput: None,
    }];
    h.machine.set(Ok(reading));
    h.app.collect_once().await;

    let (_, page) = get(&h.app, "/").await;

    for metric in [
        "cpu0_percent",
        "disk_sda_read_bytes_per_second",
        "net_br0_in_bytes_per_second",
    ] {
        assert!(
            !page.contains(&format!("/api/series/machine/{metric}?")),
            "{metric} shown: {page}"
        );
        let (status, _) = get_json(&h.app, &format!("/api/series/machine/{metric}")).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{metric}");
    }
    assert!(sparkline(&page, "Uptime").is_some(), "{page}");
}
