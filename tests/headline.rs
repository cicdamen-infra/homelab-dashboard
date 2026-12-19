//! The overview at a glance (#30): the Headline row on top, each cell coloured by its Level and unavailable when its
//! Source failed; shares drawn as meters with their thresholds, everything else as tiles; a meter per Volume; and
//! what fills `/` as one bar.

mod support;

use homelab_dashboard::sources::{SelfAssessment, SourceError, Vm, VmState};
use support::*;

const MIB: u64 = 1024 * 1024;

async fn overview(h: &Harness) -> String {
    h.app.collect_once().await;
    get(&h.app, "/").await.1
}

/// The figure of the sparkline labelled `label` on `page`: its markup, from its class (`sparkline meter` or
/// `sparkline tile`) on.
fn figure<'a>(page: &'a str, label: &str) -> &'a str {
    page.split("<figure class=\"")
        .skip(1)
        .map(|f| f.split("</figure>").next().unwrap())
        .find(|f| {
            f.starts_with("sparkline")
                && f.contains(&format!("<span class=\"label\">{label}</span>"))
        })
        .unwrap_or_else(|| panic!("no figure {label}: {page}"))
}

#[tokio::test]
async fn the_headline_shows_seven_cells_each_linking_to_its_section() {
    let h = harness();
    let page = overview(&h).await;

    for (label, href) in [
        ("CPU", "#cpu"),
        ("Memory", "#memory"),
        ("/ full", "#storage"),
        ("CPU temperature", "#temperature"),
        ("SSD life", "#drive_health"),
        ("Apps healthy", "#apps"),
        ("VMs running", "#vms"),
    ] {
        let cell = headline_cell(&page, label).unwrap_or_else(|| panic!("no {label}: {page}"));
        assert_eq!(cell.href, href, "{label}");
        assert_eq!(cell.level, "normal", "{label}");
        assert!(
            page.contains(&format!("id=\"{}\"", &href[1..])),
            "nothing for {href} to link to: {page}"
        );
    }
    let root = headline_cell(&page, "/ full").unwrap();
    assert_eq!(root.value, "40.0%");
    assert_eq!(root.sub.as_deref(), Some("of 100.0 GiB"));
    assert_eq!(
        headline_cell(&page, "CPU temperature").unwrap().value,
        "52.0 °C"
    );
    assert_eq!(headline_cell(&page, "SSD life").unwrap().value, "100.0%");
}

async fn memory_at(available_gib: u64) -> (String, String) {
    let h = harness();
    h.machine
        .set(Ok(reading(Some(10.0), 10 * GIB, available_gib * GIB)));
    let page = overview(&h).await;
    let cell = headline_cell(&page, "Memory").unwrap();
    let figure_level = sparkline(&page, "Memory in use").unwrap().level;
    assert_eq!(cell.level, figure_level, "Headline and section disagree");
    (cell.value, cell.level)
}

#[tokio::test]
async fn memory_turns_amber_at_80_percent_in_use_and_red_at_90() {
    assert_eq!(memory_at(3).await, ("70.0%".into(), "normal".into()));
    assert_eq!(memory_at(2).await, ("80.0%".into(), "amber".into()));
    assert_eq!(memory_at(1).await, ("90.0%".into(), "red".into()));
}

#[tokio::test]
async fn a_full_root_filesystem_shows_amber_on_the_headline() {
    let h = harness();
    let mut space = storage_space();
    space.filesystems[0] = filesystem("/", 85 * GIB, 100 * GIB);
    h.storage.set_space(Ok(space));
    let page = overview(&h).await;

    let root = headline_cell(&page, "/ full").unwrap();
    assert_eq!(
        (root.value.as_str(), root.level.as_str()),
        ("85.0%", "amber")
    );
    assert!(
        page.contains("<span class=\"mark amber\">"),
        "amber only in colour: {page}"
    );
}

#[tokio::test]
async fn an_app_that_is_not_synced_and_healthy_turns_the_apps_cell_red() {
    let h = harness();
    let mut cluster = empty_cluster();
    cluster.applications = vec![
        application("padel-booker", "Synced", "Healthy", &[]),
        application("agents", "OutOfSync", "Healthy", &[]),
    ];
    h.kubernetes.set(Ok(cluster));
    let page = overview(&h).await;

    let apps = headline_cell(&page, "Apps healthy").unwrap();
    assert_eq!((apps.value.as_str(), apps.level.as_str()), ("1/2", "red"));
}

#[tokio::test]
async fn a_vm_that_is_not_running_turns_the_vms_cell_red() {
    let h = harness();
    h.libvirt.set(Ok(vec![
        Vm {
            name: "haos".into(),
            state: VmState::Running,
            usage: None,
        },
        Vm {
            name: "win11".into(),
            state: VmState::ShutOff,
            usage: None,
        },
    ]));
    let page = overview(&h).await;

    let vms = headline_cell(&page, "VMs running").unwrap();
    assert_eq!((vms.value.as_str(), vms.level.as_str()), ("1/2", "red"));
}

#[tokio::test]
async fn the_ssd_cell_turns_red_when_the_self_assessment_fails_or_an_error_counter_counts() {
    let h = harness();
    let mut health = drive_health();
    health.self_assessment = SelfAssessment::Failed;
    h.smart.set(Ok(health));
    let page = overview(&h).await;
    let ssd = headline_cell(&page, "SSD life").unwrap();
    assert_eq!(ssd.level, "red");
    assert_eq!(ssd.sub.as_deref(), Some("Self-assessment FAILED"));

    let h = harness();
    let mut health = drive_health();
    health.error_counters[0].count = 3;
    h.smart.set(Ok(health));
    let page = overview(&h).await;
    let ssd = headline_cell(&page, "SSD life").unwrap();
    assert_eq!(ssd.level, "red");
    assert_eq!(ssd.sub.as_deref(), Some("Error counter above 0"));
}

#[tokio::test]
async fn a_failed_source_leaves_its_cells_unavailable_with_the_reason_and_the_rest_shown() {
    let h = harness();
    h.kubernetes
        .set(Err(SourceError("cannot list Pods: 403 Forbidden".into())));
    h.smart.set(Err(SourceError("export is stale".into())));
    let page = overview(&h).await;

    let apps = headline_cell(&page, "Apps healthy").unwrap();
    assert_eq!(apps.level, "unavailable");
    assert_eq!(
        apps.reason.as_deref(),
        Some("cannot list Pods: 403 Forbidden")
    );
    assert_eq!(
        headline_cell(&page, "SSD life").unwrap().level,
        "unavailable"
    );
    assert_eq!(headline_cell(&page, "CPU").unwrap().value, "12.5%");

    // The whole Machine failing leaves its cells unavailable rather than showing the last round as current.
    h.machine
        .set(Err(SourceError("cannot read /proc/stat".into())));
    h.clock.advance(jiff::SignedDuration::from_secs(10));
    let page = overview(&h).await;
    for label in ["CPU", "Memory", "/ full", "CPU temperature"] {
        let cell = headline_cell(&page, label).unwrap();
        assert_eq!(cell.level, "unavailable", "{label}");
        assert_eq!(
            cell.reason.as_deref(),
            Some("cannot read /proc/stat"),
            "{label}"
        );
    }
}

#[tokio::test]
async fn shares_are_meters_with_their_threshold_marks_and_other_values_are_tiles() {
    let h = harness();
    let page = overview(&h).await;

    let root = figure(&page, "/ full");
    assert!(root.starts_with("sparkline meter\""), "{root}");
    assert!(root.contains("role=\"meter\""), "{root}");
    assert_eq!(
        root.matches("class=\"tick\"").count(),
        2,
        "amber and red marks: {root}"
    );

    // A share without a threshold has a meter and no marks.
    let cpu = figure(&page, "CPU");
    assert!(cpu.starts_with("sparkline meter\""), "{cpu}");
    assert!(!cpu.contains("class=\"tick\""), "{cpu}");

    // CPU Temperature has a limit, so it is a meter too; the SSD's has none, so it is a tile.
    assert!(figure(&page, "CPU package").starts_with("sparkline meter\""));
    assert!(figure(&page, "SSD").starts_with("sparkline tile\""));
    assert!(figure(&page, "br0 in").starts_with("sparkline tile\""));

    // Every Series keeps its sparkline, meter or tile.
    for label in [
        "/ full",
        "CPU",
        "CPU package",
        "SSD",
        "br0 in",
        "Swap in use",
    ] {
        assert!(
            figure(&page, label).contains("<div class=\"chart\""),
            "{label}"
        );
    }
}

#[tokio::test]
async fn a_volume_on_the_overview_has_a_meter_turning_red_at_90_percent() {
    let h = harness();
    let mut measured = breakdown();
    measured.volume_folders = vec![volume_folder("padel-booker", "booker-data", 950 * MIB)];
    h.storage.set_breakdown(Ok(measured));
    h.app.run_slow_measurements_once().await;
    let mut cluster = empty_cluster();
    cluster.applications = vec![application(
        "padel-booker",
        "Synced",
        "Healthy",
        &[("v1", "PersistentVolumeClaim", "padel-booker", "booker-data")],
    )];
    cluster.claims = vec![claim("padel-booker", "booker-data", "1Gi", None)];
    h.kubernetes.set(Ok(cluster));
    let page = overview(&h).await;

    let row = page
        .split("<tr class=\"volume")
        .nth(1)
        .unwrap_or_else(|| panic!("no Volume: {page}"))
        .split("</tr>")
        .next()
        .unwrap();
    assert!(row.contains("data-level=\"red\""), "{row}");
    assert!(row.contains("<span class=\"share\">92.8%</span>"), "{row}");
}

#[tokio::test]
async fn what_fills_root_is_one_bar_of_its_parts_and_the_free_space() {
    let h = harness();
    h.app.run_slow_measurements_once().await;
    let page = overview(&h).await;

    let parts = page
        .split("<div class=\"parts\"")
        .nth(1)
        .unwrap_or_else(|| panic!("no bar: {page}"))
        .split("<p class=\"legend\">")
        .next()
        .unwrap();
    // 19 GiB of images in a 100 GiB `/`, then 60 GiB free.
    assert!(
        parts.contains("title=\"Container images: 19.0 GiB, 19% of /\""),
        "{parts}"
    );
    assert!(
        parts.contains("title=\"Free: 60.0 GiB, 60% of /\""),
        "{parts}"
    );
    assert_eq!(parts.matches("<div class=\"part").count(), 5, "{parts}");
}

#[tokio::test]
async fn no_style_sizes_a_figure_by_its_kind() {
    // A figure is `sparkline meter` or `sparkline tile`; a rule on `.meter` or `.tile` alone would squash every such
    // figure (the bar inside a meter is `.meter-bar`).
    let h = harness();
    let page = overview(&h).await;
    let style = page
        .split("<style>")
        .last()
        .unwrap()
        .split("</style>")
        .next()
        .unwrap();
    for kind in ["meter", "tile"] {
        for rule in [
            format!(".{kind}{{"),
            format!(".{kind} "),
            format!(".{kind}["),
        ] {
            let bare = style
                .match_indices(&rule)
                .any(|(at, _)| !style[..at].ends_with(".sparkline"));
            assert!(!bare, "a rule on {rule:?} alone: {style}");
        }
    }
}
