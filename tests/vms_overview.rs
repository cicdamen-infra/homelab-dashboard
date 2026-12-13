//! VMs on the overview (#14): every VM listed with its state, red unless running, and the Usage of running ones
//! with sparklines.

mod support;

use axum::http::StatusCode;
use homelab_dashboard::sources::{
    DiskThroughput, NetworkThroughput, SourceError, Vm, VmState, VmUsage,
};
use support::*;

fn running(name: &str) -> Vm {
    Vm {
        name: name.into(),
        state: VmState::Running,
        usage: Some(VmUsage {
            vcpus: 2,
            cpu_percent: Some(25.0),
            memory_used_bytes: Some(GIB + GIB / 2),
            memory_total_bytes: Some(2 * GIB),
            disk: Some(DiskThroughput {
                read_bytes_per_second: 2.0 * 1024.0 * 1024.0,
                write_bytes_per_second: 1024.0 * 1024.0,
            }),
            network: Some(NetworkThroughput {
                in_bytes_per_second: 512.0 * 1024.0,
                out_bytes_per_second: 300.0,
            }),
        }),
    }
}

fn stopped(name: &str, state: VmState) -> Vm {
    Vm {
        name: name.into(),
        state,
        usage: None,
    }
}

/// The VMs section of the overview.
fn vms_section(page: &str) -> &str {
    let start = page
        .find("<section class=\"vms\">")
        .unwrap_or_else(|| panic!("no VMs section: {page}"));
    let rest = &page[start..];
    &rest[..rest.find("</section>").unwrap()]
}

/// The card of the VM `name` in the VMs section, if it is listed.
fn vm_card<'a>(page: &'a str, name: &str) -> Option<&'a str> {
    let section = vms_section(page);
    let start = section.find(&format!("<article class=\"vm\" data-vm=\"{name}\">"))?;
    let rest = &section[start..];
    Some(&rest[..rest.find("</article>").unwrap()])
}

/// A VM card's state as shown, and its colour.
fn state(card: &str) -> (String, String) {
    let span = card
        .split("<span class=\"state")
        .nth(1)
        .unwrap_or_else(|| panic!("no state: {card}"));
    let level = span
        .split("data-level=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let shown = span.split_once('>').unwrap().1.split('<').next().unwrap();
    (shown.to_string(), level.to_string())
}

#[tokio::test]
async fn a_shut_off_vm_is_still_listed_and_shows_red() {
    let h = harness();
    h.libvirt.set(Ok(vec![stopped("haos", VmState::ShutOff)]));
    h.app.collect_once().await;

    let (_, page) = get(&h.app, "/").await;
    let card = vm_card(&page, "haos").unwrap_or_else(|| panic!("haos not listed: {page}"));

    assert_eq!(state(card), ("shut off".into(), "red".into()));
    assert!(sparkline(card, "CPU").is_none(), "{card}");
}

#[tokio::test]
async fn only_a_running_vm_is_not_red() {
    let h = harness();
    h.libvirt.set(Ok(vec![
        running("haos"),
        stopped("paused-vm", VmState::Paused),
        stopped("crashed-vm", VmState::Crashed),
    ]));
    h.app.collect_once().await;

    let (_, page) = get(&h.app, "/").await;

    assert_eq!(
        state(vm_card(&page, "haos").unwrap()),
        ("running".into(), "normal".into())
    );
    assert_eq!(
        state(vm_card(&page, "paused-vm").unwrap()),
        ("paused".into(), "red".into())
    );
    assert_eq!(
        state(vm_card(&page, "crashed-vm").unwrap()),
        ("crashed".into(), "red".into())
    );
}

#[tokio::test]
async fn a_running_vm_shows_its_usage_with_sparklines() {
    let h = harness();
    h.libvirt.set(Ok(vec![running("haos")]));
    h.app.collect_once().await;

    let (_, page) = get(&h.app, "/").await;
    let card = vm_card(&page, "haos").unwrap_or_else(|| panic!("{page}"));

    for (label, value, metric) in [
        ("CPU", "25.0%", "cpu_percent"),
        ("Memory used", "1.5 GiB", "memory_used_bytes"),
        ("Memory total", "2.0 GiB", "memory_total_bytes"),
        ("Disk read", "2.0 MiB/s", "disk_read_bytes_per_second"),
        ("Disk write", "1.0 MiB/s", "disk_write_bytes_per_second"),
        ("Network in", "512.0 KiB/s", "net_in_bytes_per_second"),
        ("Network out", "300 B/s", "net_out_bytes_per_second"),
    ] {
        let shown = sparkline(card, label).unwrap_or_else(|| panic!("no {label}: {card}"));
        assert_eq!(shown.value, value, "{label}");
        let (status, series) = get_json(&h.app, &shown.src).await;
        assert_eq!(status, StatusCode::OK, "{label}: {}", shown.src);
        assert_eq!(series["subject"], "vm/haos", "{label}");
        assert_eq!(series["metric"], metric, "{label}");
        assert_eq!(series["v"].as_array().unwrap().len(), 1, "{label}");
    }
}

#[tokio::test]
async fn a_vm_that_stopped_shows_red_without_its_old_usage() {
    let h = harness();
    h.libvirt.set(Ok(vec![running("haos")]));
    h.app.collect_once().await;
    h.clock.advance(jiff::SignedDuration::from_secs(10));
    h.libvirt.set(Ok(vec![stopped("haos", VmState::ShutOff)]));
    h.app.collect_once().await;

    let (_, page) = get(&h.app, "/").await;
    let card = vm_card(&page, "haos").unwrap();

    assert_eq!(state(card).1, "red");
    assert!(sparkline(card, "CPU").is_none(), "{card}");
}

#[tokio::test]
async fn a_vm_that_is_gone_is_no_longer_listed() {
    let h = harness();
    h.libvirt
        .set(Ok(vec![running("haos"), stopped("old", VmState::ShutOff)]));
    h.app.collect_once().await;
    h.libvirt.set(Ok(vec![running("haos")]));
    h.app.collect_once().await;

    let (_, page) = get(&h.app, "/").await;

    assert!(vm_card(&page, "haos").is_some());
    assert!(vm_card(&page, "old").is_none(), "{page}");
}

#[tokio::test]
async fn libvirt_failing_makes_only_the_vms_unavailable() {
    let h = harness();
    h.libvirt.set(Ok(vec![running("haos")]));
    h.app.collect_once().await;
    h.libvirt.set(Err(SourceError(
        "virsh domstats: timed out after 5s".into(),
    )));
    h.app.collect_once().await;

    let (status, page) = get(&h.app, "/").await;

    assert_eq!(status, StatusCode::OK);
    let vms = vms_section(&page);
    assert!(
        vms.contains("VMs unavailable: virsh domstats: timed out after 5s"),
        "{vms}"
    );
    assert!(vm_card(&page, "haos").is_none(), "{vms}");
    assert!(!page.contains("Machine unavailable"), "{page}");
    assert_eq!(sparkline(&page, "Memory used").unwrap().value, "4.0 GiB");
}

#[tokio::test]
async fn vms_are_listed_again_once_libvirt_answers() {
    let h = harness();
    h.libvirt.set(Err(SourceError("no socket".into())));
    h.app.collect_once().await;
    h.libvirt.set(Ok(vec![running("haos")]));
    h.app.collect_once().await;

    let (_, page) = get(&h.app, "/").await;

    assert!(!vms_section(&page).contains("unavailable"), "{page}");
    assert!(vm_card(&page, "haos").is_some());
}

#[tokio::test]
async fn no_vms_says_so() {
    let h = harness();
    h.app.collect_once().await;

    let (_, page) = get(&h.app, "/").await;

    assert!(vms_section(&page).contains("No VMs"), "{page}");
}

#[tokio::test]
async fn a_vm_name_is_escaped_on_the_page_and_in_its_series_url() {
    let h = harness();
    h.libvirt.set(Ok(vec![running("win<11> & co")]));
    h.app.collect_once().await;

    let (_, page) = get(&h.app, "/").await;
    let card = vm_card(&page, "win&lt;11&gt; &amp; co").unwrap_or_else(|| panic!("{page}"));
    let shown = sparkline(card, "CPU").unwrap();
    let (status, series) = get_json(&h.app, &shown.src).await;

    assert_eq!(status, StatusCode::OK, "{}", shown.src);
    assert_eq!(series["subject"], "vm/win<11> & co");
}
