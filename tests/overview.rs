mod support;

use axum::http::StatusCode;
use support::*;

#[tokio::test]
async fn overview_shows_machine_cpu_and_memory_after_a_collection_round() {
    let h = harness();
    h.machine.set(Ok(reading(Some(37.5), 11 * GIB, 7 * GIB)));

    h.app.collect_once().await;
    let (status, page) = get(&h.app, "/").await;

    assert_eq!(status, StatusCode::OK);
    let cpu =
        headline_cell(&page, "CPU").unwrap_or_else(|| panic!("no CPU on the Headline: {page}"));
    assert_eq!(cpu.value, "37.5%");
    let memory = headline_cell(&page, "Memory").unwrap();
    // 11 GiB less 7 GiB available is 4 GiB in use.
    assert_eq!(memory.value, "36.4%");
    assert_eq!(memory.sub.as_deref(), Some("4.0 GiB used of 11.0 GiB"));
}

#[tokio::test]
async fn a_failing_source_shows_unavailable_and_the_page_still_renders() {
    let h = harness();
    h.machine.set(Err(homelab_dashboard::sources::SourceError(
        "cannot read /proc/stat".into(),
    )));

    h.app.collect_once().await;
    let (status, page) = get(&h.app, "/").await;

    assert_eq!(status, StatusCode::OK);
    assert!(page.contains("Machine"), "section heading missing: {page}");
    assert!(
        page.contains("unavailable"),
        "unavailable marker missing: {page}"
    );
    assert!(
        page.contains("cannot read /proc/stat"),
        "reason missing: {page}"
    );
}

#[tokio::test]
async fn a_source_that_recovers_is_no_longer_unavailable() {
    let h = harness();
    h.machine
        .set(Err(homelab_dashboard::sources::SourceError("boom".into())));
    h.app.collect_once().await;

    h.machine.set(Ok(reading(Some(5.0), 11 * GIB, 7 * GIB)));
    h.clock.advance(jiff::SignedDuration::from_secs(10));
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    assert!(
        !page.contains(r#"class="unavailable""#),
        "still marked unavailable: {page}"
    );
    assert!(page.contains("5.0%"), "{page}");
}

#[tokio::test]
async fn overview_shows_when_the_machine_was_last_read() {
    let h = harness();
    h.app.collect_once().await;
    h.clock.advance(jiff::SignedDuration::from_secs(10));
    h.app.collect_once().await;

    let (_, page) = get(&h.app, "/").await;

    assert!(
        page.contains("2026-12-12T18:00:10Z"),
        "last reading time missing: {page}"
    );
}

#[tokio::test]
async fn overview_refreshes_itself_in_place_every_round_and_reloads_every_minute_without_scripts() {
    let h = harness();
    let (_, page) = get(&h.app, "/").await;
    assert!(page.contains("const REFRESH_MS = 10000;"), "{page}");
    assert!(
        page.contains(r#"<noscript><meta http-equiv="refresh" content="60"></noscript>"#),
        "{page}"
    );
}

#[tokio::test]
async fn an_unavailable_machine_still_shows_when_it_was_last_read() {
    let h = harness();
    h.app.collect_once().await;
    h.clock.advance(jiff::SignedDuration::from_secs(10));
    h.machine
        .set(Err(homelab_dashboard::sources::SourceError("boom".into())));
    h.app.collect_once().await;

    let (_, page) = get(&h.app, "/").await;

    assert!(page.contains("unavailable"), "{page}");
    assert!(
        page.contains("2026-12-12T18:00:00Z"),
        "last good reading time missing: {page}"
    );
}

#[tokio::test]
async fn cpu_is_never_shown_from_an_older_round_than_the_memory_next_to_it() {
    let h = harness();
    h.machine.set(Ok(reading(Some(37.5), 11 * GIB, 7 * GIB)));
    h.app.collect_once().await;
    h.clock.advance(jiff::SignedDuration::from_secs(10));
    h.machine.set(Ok(reading(None, 11 * GIB, 6 * GIB)));
    h.app.collect_once().await;

    let (_, page) = get(&h.app, "/").await;

    assert!(!page.contains("37.5%"), "stale CPU shown: {page}");
    assert!(page.contains("5.0 GiB used"), "{page}");
}
