//! Volumes (#13): each Volume under the App that deployed it, with used space and capacity; Volumes no App owns
//! listed apart; each App's total; and a 7-day chart per Volume.

mod support;

use homelab_dashboard::sources::ClusterObjects;
use support::*;

const MIB: u64 = 1024 * 1024;

/// padel-booker, which deploys the `booker-data` claim in its namespace.
fn padel_booker_cluster() -> ClusterObjects {
    let mut cluster = empty_cluster();
    cluster.applications = vec![application(
        "padel-booker",
        "Synced",
        "Healthy",
        &[
            ("apps/v1", "Deployment", "padel-booker", "booker"),
            ("v1", "PersistentVolumeClaim", "padel-booker", "booker-data"),
        ],
    )];
    cluster.claims = vec![claim("padel-booker", "booker-data", "1Gi", None)];
    cluster
}

/// A harness after a slow measurement finding `folders` and one round with the cluster holding `cluster`.
async fn collected(
    cluster: ClusterObjects,
    folders: Vec<homelab_dashboard::sources::VolumeFolder>,
) -> Harness {
    let h = harness();
    let mut measured = breakdown();
    measured.volume_folders = folders;
    h.storage.set_breakdown(Ok(measured));
    h.app.run_slow_measurements_once().await;
    h.kubernetes.set(Ok(cluster));
    h.app.collect_once().await;
    h
}

/// One Volume's row on a page, found by `namespace/name`: its used space and capacity as shown.
fn volume_row(page: &str, volume: &str) -> Option<(String, String)> {
    let row = page
        .split("<tr class=\"volume")
        .skip(1)
        .map(|r| r.split("</tr>").next().unwrap())
        .find(|r| r.contains(&format!("data-volume=\"{volume}\"")))?;
    let cell = |class: &str| {
        row.split(&format!("<td class=\"{class}\">"))
            .nth(1)
            .map(|c| c.split("</td>").next().unwrap().to_string())
    };
    Some((cell("used")?, cell("capacity")?))
}

#[tokio::test]
async fn an_apps_volume_shows_under_it_with_used_space_and_capacity() {
    let h = collected(
        padel_booker_cluster(),
        vec![volume_folder("padel-booker", "booker-data", 120 * MIB)],
    )
    .await;

    let (_, overview) = get(&h.app, "/").await;

    let card = section(&overview, "padel-booker").unwrap_or_else(|| panic!("{overview}"));
    assert_eq!(
        volume_row(card, "padel-booker/booker-data"),
        Some(("120.0 MiB".into(), "1.0 GiB".into())),
        "{card}"
    );
}

/// The overview's list of Volumes no App owns.
fn unowned_volumes(page: &str) -> &str {
    page.split("<section class=\"group unowned-volumes\">")
        .nth(1)
        .unwrap_or_else(|| panic!("no unowned Volumes: {page}"))
        .split("</section>")
        .next()
        .unwrap()
}

#[tokio::test]
async fn a_volume_whose_claim_no_app_owns_is_listed_as_unowned() {
    let mut cluster = padel_booker_cluster();
    cluster
        .claims
        .push(claim("default", "scratch", "5Gi", None));
    let h = collected(
        cluster,
        vec![
            volume_folder("default", "scratch", 3 * MIB),
            volume_folder("padel-booker", "booker-data", 120 * MIB),
        ],
    )
    .await;

    let (_, page) = get(&h.app, "/").await;

    let unowned = unowned_volumes(&page);
    assert_eq!(
        volume_row(unowned, "default/scratch"),
        Some(("3.0 MiB".into(), "5.0 GiB".into()))
    );
    assert!(
        volume_row(unowned, "padel-booker/booker-data").is_none(),
        "{unowned}"
    );
    let card = section(&page, "padel-booker").unwrap();
    assert!(volume_row(card, "default/scratch").is_none(), "{card}");
}

#[tokio::test]
async fn data_left_behind_after_its_claim_is_gone_is_listed_as_unowned() {
    // local-path-retain keeps the folder when an App and its claim are deleted.
    let h = collected(
        padel_booker_cluster(),
        vec![
            volume_folder("old-app", "data", 40 * MIB),
            volume_folder("padel-booker", "booker-data", 120 * MIB),
        ],
    )
    .await;

    let (_, page) = get(&h.app, "/").await;

    assert_eq!(
        volume_row(unowned_volumes(&page), "old-app/data"),
        Some(("40.0 MiB".into(), "–".into()))
    );
}

#[tokio::test]
async fn a_sandboxs_claim_belongs_to_the_app_that_deploys_the_sandbox() {
    let mut cluster = empty_cluster();
    cluster.applications = vec![application(
        "agents",
        "Synced",
        "Healthy",
        &[(
            "agents.x-k8s.io/v1beta1",
            "Sandbox",
            "agents",
            "agent-personal",
        )],
    )];
    cluster.claims = vec![claim(
        "agents",
        "workspace-agent-personal",
        "20Gi",
        Some(("agents.x-k8s.io/v1beta1", "Sandbox", "agent-personal")),
    )];
    let h = collected(
        cluster,
        vec![volume_folder(
            "agents",
            "workspace-agent-personal",
            300 * MIB,
        )],
    )
    .await;

    let (_, page) = get(&h.app, "/").await;

    let card = section(&page, "agents").unwrap();
    assert_eq!(
        volume_row(card, "agents/workspace-agent-personal"),
        Some(("300.0 MiB".into(), "20.0 GiB".into()))
    );
    assert!(!page.contains("unowned-volumes"), "{page}");
}

/// What an App's card says its Volumes use in all.
fn volume_total(card: &str) -> Option<&str> {
    card.split("<p class=\"volume-usage\">")
        .nth(1)?
        .split("</p>")
        .next()
}

#[tokio::test]
async fn an_apps_card_shows_what_its_volumes_use_in_all() {
    let mut cluster = padel_booker_cluster();
    cluster.applications = vec![application(
        "padel-booker",
        "Synced",
        "Healthy",
        &[
            ("v1", "PersistentVolumeClaim", "padel-booker", "booker-data"),
            ("v1", "PersistentVolumeClaim", "padel-booker", "screenshots"),
        ],
    )];
    cluster
        .claims
        .push(claim("padel-booker", "screenshots", "1Gi", None));
    let h = collected(
        cluster,
        vec![
            volume_folder("padel-booker", "booker-data", 120 * MIB),
            volume_folder("padel-booker", "screenshots", 8 * MIB),
        ],
    )
    .await;

    let (_, page) = get(&h.app, "/").await;

    let card = section(&page, "padel-booker").unwrap();
    assert_eq!(
        volume_total(card),
        Some("Volumes: 128.0 MiB of 2.0 GiB"),
        "{card}"
    );
}

#[tokio::test]
async fn an_app_without_volumes_shows_no_volume_total() {
    let mut cluster = padel_booker_cluster();
    cluster
        .applications
        .push(application("argocd", "Synced", "Healthy", &[]));
    let h = collected(cluster, Vec::new()).await;

    let (_, page) = get(&h.app, "/").await;

    assert_eq!(volume_total(section(&page, "argocd").unwrap()), None);
}

/// Where the 7-day chart captioned `caption` on a page gets its data, unescaped.
fn week_chart_src(page: &str, caption: &str) -> Option<String> {
    let chart = page
        .split("<figure class=\"week-chart\">")
        .skip(1)
        .map(|f| f.split("</figure>").next().unwrap())
        .find(|f| f.contains(&format!("<figcaption>{caption}</figcaption>")))?;
    Some(
        chart
            .split("data-src=\"")
            .nth(1)?
            .split('"')
            .next()?
            .replace("&amp;", "&"),
    )
}

#[tokio::test]
async fn the_app_page_lists_its_volumes_each_with_a_7_day_chart_of_used_space() {
    let h = collected(
        padel_booker_cluster(),
        vec![volume_folder("padel-booker", "booker-data", 100 * MIB)],
    )
    .await;
    h.clock.advance(jiff::SignedDuration::from_hours(3 * 24));
    let mut measured = breakdown();
    measured.volume_folders = vec![volume_folder("padel-booker", "booker-data", 140 * MIB)];
    h.storage.set_breakdown(Ok(measured));
    h.app.run_slow_measurements_once().await;
    h.app.collect_once().await;

    let (_, page) = get(&h.app, "/apps/padel-booker").await;

    assert_eq!(
        volume_row(&page, "padel-booker/booker-data"),
        Some(("140.0 MiB".into(), "1.0 GiB".into())),
        "{page}"
    );
    let src = week_chart_src(&page, "padel-booker/booker-data used")
        .unwrap_or_else(|| panic!("no Volume chart: {page}"));
    assert!(
        src.starts_with("/api/series/volume%2Fpadel-booker%2Fbooker-data/used_bytes?"),
        "{src}"
    );
    let (status, series) = get_json(&h.app, &src).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(series["unit"], "bytes");
    // The measurement 3 days ago, from history, and the one now.
    let values: Vec<f64> = series["v"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap() / MIB as f64)
        .collect();
    assert_eq!(values, vec![100.0, 140.0]);
}

#[tokio::test]
async fn when_the_folders_cannot_be_measured_used_space_is_not_shown_from_an_old_measurement() {
    let h = collected(
        padel_booker_cluster(),
        vec![volume_folder("padel-booker", "booker-data", 120 * MIB)],
    )
    .await;
    h.storage
        .set_breakdown(Err(homelab_dashboard::sources::SourceError(
            "cannot read storage folder".into(),
        )));
    h.app.run_slow_measurements_once().await;
    h.clock.advance(jiff::SignedDuration::from_secs(10));
    h.app.collect_once().await;

    let (_, page) = get(&h.app, "/").await;

    let card = section(&page, "padel-booker").unwrap();
    assert_eq!(
        volume_row(card, "padel-booker/booker-data"),
        Some(("–".into(), "1.0 GiB".into()))
    );
    assert_eq!(volume_total(card), Some("Volumes: – of 1.0 GiB"));
}

#[tokio::test]
async fn an_unowned_volume_has_a_7_day_chart_on_the_overview() {
    let h = collected(
        padel_booker_cluster(),
        vec![
            volume_folder("old-app", "data", 40 * MIB),
            volume_folder("padel-booker", "booker-data", 120 * MIB),
        ],
    )
    .await;

    let (_, page) = get(&h.app, "/").await;

    let src = week_chart_src(unowned_volumes(&page), "old-app/data used")
        .unwrap_or_else(|| panic!("no chart: {page}"));
    let (status, series) = get_json(&h.app, &src).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(series["v"][0].as_f64().unwrap(), (40 * MIB) as f64);
}
