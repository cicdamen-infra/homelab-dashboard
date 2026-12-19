//! Apps on the overview (#11): every Argo CD Application with its Status, CPU and memory, the Pods its owner chains
//! link to it, and the Kubernetes source failing on its own.

mod support;

use axum::http::StatusCode;
use homelab_dashboard::sources::{ClusterObjects, SourceError};
use support::*;

/// The overview after one round with the cluster holding `cluster`.
async fn overview_of(cluster: ClusterObjects) -> String {
    let h = harness();
    h.kubernetes.set(Ok(cluster));
    h.app.collect_once().await;
    get(&h.app, "/").await.1
}

/// An App's card on the overview, found by its name.
fn app_card<'a>(page: &'a str, name: &str) -> &'a str {
    section(page, name).unwrap_or_else(|| panic!("no App {name}: {page}"))
}

/// An App's Status as shown, and its colour.
fn status(card: &str) -> (String, String) {
    let status = card
        .split("<p class=\"status")
        .nth(1)
        .unwrap_or_else(|| panic!("no status: {card}"));
    let level = status
        .split("data-level=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let text = status.split_once('>').unwrap().1.split('<').next().unwrap();
    (text.to_string(), level.to_string())
}

#[tokio::test]
async fn an_app_shows_normal_only_when_synced_and_healthy() {
    let mut cluster = empty_cluster();
    cluster.applications = vec![
        application("padel-booker", "Synced", "Healthy", &[]),
        application("agents", "OutOfSync", "Healthy", &[]),
        application("argocd", "Synced", "Degraded", &[]),
        application("storage", "Synced", "Progressing", &[]),
    ];

    let page = overview_of(cluster).await;

    let shown = |name| status(app_card(&page, name));
    assert_eq!(
        shown("padel-booker"),
        ("Synced, Healthy".into(), "normal".into())
    );
    assert_eq!(shown("agents"), ("OutOfSync, Healthy".into(), "red".into()));
    assert_eq!(shown("argocd"), ("Synced, Degraded".into(), "red".into()));
    assert_eq!(
        shown("storage"),
        ("Synced, Progressing".into(), "red".into())
    );
}

/// The `agents` App: a Sandbox in `agents` and a CronJob in `agents-ops`, each with one Pod using some CPU and
/// memory, beside an unrelated Pod in `agents` that no App deployed.
fn agents_cluster() -> ClusterObjects {
    let mut cluster = empty_cluster();
    cluster.applications = vec![application(
        "agents",
        "Synced",
        "Healthy",
        &[
            (
                "agents.x-k8s.io/v1beta1",
                "Sandbox",
                "agents",
                "agent-personal",
            ),
            ("batch/v1", "CronJob", "agents-ops", "github-token"),
            ("v1", "Namespace", "", "agents"),
        ],
    )];
    cluster.pods = vec![
        pod(
            "agents",
            "agent-personal",
            ("agents.x-k8s.io/v1beta1", "Sandbox", "agent-personal"),
        ),
        pod(
            "agents-ops",
            "github-token-1-abcde",
            ("batch/v1", "Job", "github-token-1"),
        ),
        pod("agents", "stray-1", ("apps/v1", "ReplicaSet", "stray-1")),
    ];
    cluster.owners = vec![
        owner(
            "Job",
            "agents-ops",
            "github-token-1",
            ("batch/v1", "CronJob", "github-token"),
        ),
        owner(
            "ReplicaSet",
            "agents",
            "stray-1",
            ("apps/v1", "Deployment", "stray"),
        ),
    ];
    cluster.pod_metrics = Ok(vec![
        pod_metrics("agents", "agent-personal", "250m", "256Mi"),
        pod_metrics("agents-ops", "github-token-1-abcde", "100m", "64Mi"),
        pod_metrics("agents", "stray-1", "1", "1Gi"),
    ]);
    cluster
}

#[tokio::test]
async fn an_apps_pods_count_in_every_namespace_it_spans_and_only_through_their_owners() {
    let page = overview_of(agents_cluster()).await;

    let card = app_card(&page, "agents");
    assert!(card.contains("2 Pods"), "{card}");
    // 250m + 100m and 256 MiB + 64 MiB, without the stray Pod's 1 core and 1 GiB.
    assert_eq!(sparkline(card, "CPU").unwrap().value, "350 millicores");
    assert_eq!(sparkline(card, "Memory").unwrap().value, "320.0 MiB");
}

#[tokio::test]
async fn pods_no_app_owns_are_summed_apart() {
    let page = overview_of(agents_cluster()).await;

    let unowned = page
        .split("<p class=\"unowned\">")
        .nth(1)
        .unwrap_or_else(|| panic!("no unowned Pods: {page}"))
        .split("</p>")
        .next()
        .unwrap();
    assert_eq!(
        unowned,
        "Not in any App: 1 Pod, using 1.00 cores and 1.0 GiB"
    );
}

#[tokio::test]
async fn app_cpu_and_memory_have_sparklines_with_history() {
    let h = harness();
    h.kubernetes.set(Ok(agents_cluster()));
    h.app.collect_once().await;
    h.clock.advance(jiff::SignedDuration::from_secs(10));
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    let card = app_card(&page, "agents");
    for (label, metric, unit) in [
        ("CPU", "cpu_cores", "cores"),
        ("Memory", "memory_bytes", "bytes"),
    ] {
        let shown = sparkline(card, label).unwrap_or_else(|| panic!("no {label}: {card}"));
        assert!(
            shown
                .src
                .starts_with(&format!("/api/series/app%2Fagents/{metric}?")),
            "{}",
            shown.src
        );
        let (status, series) = get_json(&h.app, &shown.src).await;
        assert_eq!(status, StatusCode::OK, "{metric}");
        assert_eq!(series["subject"], "app/agents");
        assert_eq!(series["unit"], unit);
        // Two rounds in the same minute, averaged into one sparkline point.
        assert_eq!(series["v"].as_array().unwrap().len(), 1, "{metric}");
    }
}

#[tokio::test]
async fn kubernetes_failing_makes_only_the_apps_unavailable() {
    let h = harness();
    h.kubernetes
        .set(Err(SourceError("cannot list Pods: 403 Forbidden".into())));
    h.app.collect_once().await;
    let (status, page) = get(&h.app, "/").await;

    assert_eq!(status, StatusCode::OK);
    assert!(
        page.contains("Apps unavailable: cannot list Pods: 403 Forbidden"),
        "{page}"
    );
    assert_eq!(
        headline_cell(&page, "CPU").map(|c| c.value),
        Some("12.5%".into()),
        "Machine missing: {page}"
    );
}

#[tokio::test]
async fn after_kubernetes_fails_the_last_statuses_are_not_shown_as_current() {
    let h = harness();
    h.kubernetes.set(Ok(agents_cluster()));
    h.app.collect_once().await;
    h.clock.advance(jiff::SignedDuration::from_secs(10));
    h.kubernetes
        .set(Err(SourceError("connection refused".into())));
    h.app.collect_once().await;
    let (_, page) = get(&h.app, "/").await;

    assert!(
        page.contains("Apps unavailable: connection refused"),
        "{page}"
    );
    assert!(
        page.contains("Last read 2026-12-12T18:00:00Z"),
        "when the Apps were last read: {page}"
    );
    assert!(
        section(&page, "agents").is_none(),
        "stale App shown: {page}"
    );
}

#[tokio::test]
async fn metrics_server_failing_keeps_the_statuses_and_says_cpu_and_memory_are_unavailable() {
    let mut cluster = agents_cluster();
    cluster.pod_metrics = Err(SourceError("cannot list PodMetrics: 503".into()));

    let page = overview_of(cluster).await;

    assert!(
        page.contains("App CPU and memory unavailable: cannot list PodMetrics: 503"),
        "{page}"
    );
    let card = app_card(&page, "agents");
    assert_eq!(status(card), ("Synced, Healthy".into(), "normal".into()));
    assert!(card.contains("2 Pods"), "{card}");
}
