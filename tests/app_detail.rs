//! The App detail page (#12): an App's Pods with their phase, restarts, CPU and memory, and 7-day charts of the App's
//! CPU and memory.

mod support;

use axum::http::StatusCode;
use homelab_dashboard::sources::ClusterObjects;
use support::*;

/// The `agents` App: a Sandbox and a Deployment's Pod in `agents`, each using some CPU and memory.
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
            ("apps/v1", "Deployment", "agents", "controller"),
        ],
    )];
    cluster.pods = vec![
        pod(
            "agents",
            "agent-personal",
            ("agents.x-k8s.io/v1beta1", "Sandbox", "agent-personal"),
        ),
        pod(
            "agents",
            "controller-7d9f-x2x4q",
            ("apps/v1", "ReplicaSet", "controller-7d9f"),
        ),
    ];
    cluster.owners = vec![owner(
        "ReplicaSet",
        "agents",
        "controller-7d9f",
        ("apps/v1", "Deployment", "controller"),
    )];
    cluster.pod_metrics = Ok(vec![
        pod_metrics("agents", "agent-personal", "250m", "256Mi"),
        pod_metrics("agents", "controller-7d9f-x2x4q", "5m", "48Mi"),
    ]);
    cluster
}

/// One Pod's row on an App page, found by `namespace/name`.
#[derive(Debug)]
struct PodRow {
    phase: String,
    restarts: String,
    cpu: String,
    memory: String,
    /// Its colour: `normal` or `red`.
    level: String,
}

/// The row of the Pod `pod` (`namespace/name`) on an App page, if it has one.
fn pod_row(page: &str, pod: &str) -> Option<PodRow> {
    let row = page
        .split("<tr class=\"pod")
        .skip(1)
        .map(|r| r.split("</tr>").next().unwrap())
        .find(|r| r.contains(&format!("data-pod=\"{pod}\"")))?;
    let cell = |class: &str| {
        row.split(&format!("<td class=\"{class}\">"))
            .nth(1)
            .map(|c| c.split("</td>").next().unwrap().to_string())
    };
    Some(PodRow {
        phase: cell("phase")?,
        restarts: cell("restarts")?,
        cpu: cell("cpu")?,
        memory: cell("memory")?,
        level: row
            .split("data-level=\"")
            .nth(1)?
            .split('"')
            .next()?
            .to_string(),
    })
}

/// A harness after one round with the cluster holding `cluster`.
async fn collected(cluster: ClusterObjects) -> Harness {
    let h = harness();
    h.kubernetes.set(Ok(cluster));
    h.app.collect_once().await;
    h
}

#[tokio::test]
async fn every_app_on_the_overview_links_to_its_page_listing_its_pods() {
    let h = collected(agents_cluster()).await;
    let (_, overview) = get(&h.app, "/").await;
    assert!(
        overview.contains("<a href=\"/apps/agents\">agents</a>"),
        "{overview}"
    );

    let (status, page) = get(&h.app, "/apps/agents").await;

    assert_eq!(status, StatusCode::OK);
    // The Sandbox is an ordinary Pod of the agents App.
    let sandbox =
        pod_row(&page, "agents/agent-personal").unwrap_or_else(|| panic!("no Sandbox Pod: {page}"));
    assert_eq!(sandbox.phase, "Running");
    assert_eq!(sandbox.restarts, "0");
    assert_eq!(sandbox.cpu, "250 millicores");
    assert_eq!(sandbox.memory, "256.0 MiB");
    assert_eq!(sandbox.level, "normal");
    assert!(
        pod_row(&page, "agents/controller-7d9f-x2x4q").is_some(),
        "{page}"
    );
}

/// `pod` changed by `change`, made to its JSON.
fn patched(
    pod: k8s_openapi::api::core::v1::Pod,
    change: impl FnOnce(&mut serde_json::Value),
) -> k8s_openapi::api::core::v1::Pod {
    let mut json = serde_json::to_value(pod).unwrap();
    change(&mut json);
    from_json(json)
}

/// The Pod's only container: restarted `restarts` times, and now waiting in `CrashLoopBackOff`.
fn crash_looping(
    pod: k8s_openapi::api::core::v1::Pod,
    restarts: i32,
) -> k8s_openapi::api::core::v1::Pod {
    patched(pod, |json| {
        json["status"]["containerStatuses"][0]["ready"] = false.into();
        json["status"]["containerStatuses"][0]["restartCount"] = restarts.into();
        json["status"]["containerStatuses"][0]["state"] =
            serde_json::json!({"waiting": {"reason": "CrashLoopBackOff"}});
    })
}

#[tokio::test]
async fn a_crash_looping_or_unready_pod_shows_red_inside_a_healthy_app() {
    let mut cluster = agents_cluster();
    cluster.pods[0] = crash_looping(cluster.pods[0].clone(), 17);
    cluster.pods[1] = patched(cluster.pods[1].clone(), |json| {
        json["status"]["containerStatuses"][0]["ready"] = false.into();
    });
    let h = collected(cluster).await;

    let (_, page) = get(&h.app, "/apps/agents").await;

    assert!(page.contains("Synced, Healthy"), "{page}");
    let crashing = pod_row(&page, "agents/agent-personal").unwrap();
    assert_eq!(crashing.level, "red");
    assert_eq!(crashing.restarts, "17");
    assert!(crashing.phase.contains("CrashLoopBackOff"), "{crashing:?}");
    assert_eq!(
        pod_row(&page, "agents/controller-7d9f-x2x4q")
            .unwrap()
            .level,
        "red"
    );
}

#[tokio::test]
async fn memory_is_shown_against_its_limit_when_the_pod_has_one() {
    let mut cluster = agents_cluster();
    cluster.pods[0] = patched(cluster.pods[0].clone(), |json| {
        json["spec"]["containers"][0]["resources"] =
            serde_json::json!({"limits": {"memory": "1Gi"}});
    });
    let h = collected(cluster).await;

    let (_, page) = get(&h.app, "/apps/agents").await;

    assert_eq!(
        pod_row(&page, "agents/agent-personal").unwrap().memory,
        "256.0 MiB of 1.0 GiB (25%)"
    );
    // No limit, so nothing to compare with.
    assert_eq!(
        pod_row(&page, "agents/controller-7d9f-x2x4q")
            .unwrap()
            .memory,
        "48.0 MiB"
    );
}

/// Where the 7-day chart labelled `label` on an App page gets its data, unescaped.
fn week_chart_src(page: &str, label: &str) -> Option<String> {
    let chart = page
        .split("<figure class=\"week-chart\">")
        .skip(1)
        .map(|f| f.split("</figure>").next().unwrap())
        .find(|f| f.contains(&format!("<figcaption>{label}</figcaption>")))?;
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
async fn the_apps_cpu_and_memory_have_7_day_charts_reaching_back_past_a_day() {
    let h = harness();
    h.kubernetes.set(Ok(agents_cluster()));
    h.app.collect_once().await;
    h.clock.advance(jiff::SignedDuration::from_hours(3 * 24));
    h.app.collect_once().await;

    let (_, page) = get(&h.app, "/apps/agents").await;

    for (label, metric, first) in [
        ("CPU", "cpu_cores", 0.255),
        ("Memory", "memory_bytes", 304.0 * 1024.0 * 1024.0),
    ] {
        let src =
            week_chart_src(&page, label).unwrap_or_else(|| panic!("no {label} chart: {page}"));
        assert!(
            src.starts_with(&format!(
                "/api/series/app%2Fagents/{metric}?from=2026-12-08T18:00:00Z&to=2026-12-15T18:00:00Z"
            )),
            "{src}"
        );
        let (status, series) = get_json(&h.app, &src).await;
        assert_eq!(status, StatusCode::OK, "{metric}");
        // The round 3 days ago, averaged into history, and the one now.
        let times = series["t"].as_array().unwrap();
        assert_eq!(times.len(), 2, "{metric}: {series}");
        assert_eq!(times[0], start().as_millisecond());
        assert!(
            (series["v"][0].as_f64().unwrap() - first).abs() < 1e-9,
            "{metric}: {series}"
        );
    }
}

#[tokio::test]
async fn an_app_not_in_the_cluster_has_no_page() {
    let h = collected(agents_cluster()).await;

    let (status, _) = get(&h.app, "/apps/padel-booker").await;

    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn after_kubernetes_fails_the_page_says_so_instead_of_showing_old_pods_as_current() {
    let h = collected(agents_cluster()).await;
    h.clock.advance(jiff::SignedDuration::from_secs(10));
    h.kubernetes
        .set(Err(homelab_dashboard::sources::SourceError(
            "connection refused".into(),
        )));
    h.app.collect_once().await;

    let (status, page) = get(&h.app, "/apps/agents").await;

    assert_eq!(status, StatusCode::OK);
    assert!(
        page.contains("Apps unavailable: connection refused"),
        "{page}"
    );
    assert!(page.contains("Last read 2026-12-12T18:00:00Z"), "{page}");
    assert!(
        pod_row(&page, "agents/agent-personal").is_none(),
        "stale Pod: {page}"
    );
    assert!(!page.contains("Synced, Healthy"), "stale Status: {page}");
    // History is still history.
    assert!(week_chart_src(&page, "CPU").is_some(), "{page}");
}

#[tokio::test]
async fn a_pod_that_ran_to_completion_is_not_red_though_never_ready() {
    let mut cluster = agents_cluster();
    cluster.pods[1] = patched(cluster.pods[1].clone(), |json| {
        json["status"]["phase"] = "Succeeded".into();
        json["status"]["containerStatuses"][0]["ready"] = false.into();
    });
    let h = collected(cluster).await;

    let (_, page) = get(&h.app, "/apps/agents").await;

    let finished = pod_row(&page, "agents/controller-7d9f-x2x4q").unwrap();
    assert_eq!(finished.phase, "Succeeded");
    assert_eq!(finished.level, "normal");
}
