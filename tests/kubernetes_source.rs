//! Smoke test of the Kubernetes source's mapping, fed the objects recorded from `homelab`'s cluster. The real source
//! lists these same objects from the API; the expected values are worked out in
//! `tests/fixtures/kubernetes/README.md`.

use std::path::Path;

use homelab_dashboard::sources::{
    App, ClusterObjects, KubernetesReading, apps_from_cluster_objects,
};

const KI: f64 = 1024.0;

fn recorded<T: serde::de::DeserializeOwned>(file: &str) -> T {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/kubernetes")
        .join(file);
    let json = std::fs::read_to_string(&path).unwrap();
    serde_json::from_str(&json).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn recording() -> KubernetesReading {
    apps_from_cluster_objects(&ClusterObjects {
        applications: recorded("applications.json"),
        pods: recorded("pods.json"),
        owners: recorded("owners.json"),
        pod_metrics: Ok(recorded("podmetrics.json")),
        claims: Vec::new(),
    })
}

fn app<'a>(reading: &'a KubernetesReading, name: &str) -> &'a App {
    reading
        .apps
        .iter()
        .find(|a| a.name == name)
        .unwrap_or_else(|| panic!("no App {name}"))
}

fn pod_names(app: &App) -> Vec<String> {
    let mut names: Vec<_> = app
        .pods
        .iter()
        .map(|p| format!("{}/{}", p.namespace, p.name))
        .collect();
    names.sort();
    names
}

#[test]
fn every_application_is_an_app_with_its_status_including_the_dashboard() {
    let reading = recording();

    let names: Vec<_> = reading.apps.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "agent-sandbox",
            "agents",
            "argocd",
            "gvisor",
            "homelab-dashboard",
            "padel-booker",
            "root",
            "storage",
            "traefik",
        ]
    );
    let dashboard = app(&reading, "homelab-dashboard");
    assert_eq!(dashboard.sync, "Synced");
    assert_eq!(dashboard.health, "Healthy");
    assert_eq!(
        pod_names(dashboard),
        ["homelab-dashboard/dashboard-765b7d9f55-dnpgq"]
    );
}

#[test]
fn pods_link_to_their_app_through_their_owner_chain() {
    let reading = recording();

    // Pod → ReplicaSet → Deployment, and Pod → StatefulSet.
    assert_eq!(
        pod_names(app(&reading, "argocd")),
        [
            "argocd/argocd-application-controller-0",
            "argocd/argocd-applicationset-controller-b7669f646-bp7qn",
            "argocd/argocd-dex-server-569b757-hn8ck",
            "argocd/argocd-notifications-controller-58ff87546-9vbzz",
            "argocd/argocd-redis-b9496d8bf-2fpp9",
            "argocd/argocd-repo-server-7996d8c6b4-b6gjt",
            "argocd/argocd-server-76755b46f8-bsgcn",
        ]
    );
    assert_eq!(
        pod_names(app(&reading, "padel-booker")),
        ["padel-booker/booker-74d5f99f-4nkwh"]
    );
    assert_eq!(
        pod_names(app(&reading, "agent-sandbox")),
        ["agent-sandbox-system/agent-sandbox-controller-777499d6c4-rl6d5"]
    );
}

#[test]
fn the_agents_app_has_its_sandbox_and_its_jobs_across_two_namespaces() {
    let reading = recording();

    // Pod → Sandbox in `agents`; Pod → Job → CronJob and Pod → Job in `agents-ops`.
    assert_eq!(
        pod_names(app(&reading, "agents")),
        [
            "agents-ops/github-token-1797106221-5pkhv",
            "agents-ops/github-token-1797106221-bmwnv",
            "agents-ops/github-token-1797106221-bqxxd",
            "agents-ops/github-token-29953140-l4jnf",
            "agents-ops/roll-sandboxes-vxvnm",
            "agents/agent-personal",
        ]
    );
}

#[test]
fn pods_no_app_deployed_are_unowned_even_in_an_apps_namespace() {
    let reading = recording();

    // k3s deploys traefik itself (a HelmChart); the traefik App only configures it, so its Pod is unowned although
    // a Deployment of the same name runs in kube-system.
    assert!(app(&reading, "traefik").pods.is_empty());
    let mut unowned: Vec<_> = reading
        .unowned_pods
        .iter()
        .map(|p| format!("{}/{}", p.namespace, p.name))
        .collect();
    unowned.sort();
    assert_eq!(
        unowned,
        [
            "kube-system/coredns-c4dbffb5f-7th4c",
            "kube-system/helm-install-traefik-crd-ktc76",
            "kube-system/helm-install-traefik-kr59w",
            "kube-system/local-path-provisioner-5c4dc5d66d-dv5wc",
            "kube-system/metrics-server-786d997795-zn5z9",
            "kube-system/traefik-7c875ccbd8-8fb6h",
        ]
    );
}

#[test]
fn an_apps_cpu_and_memory_are_summed_over_its_pods_and_their_containers() {
    let reading = recording();

    // agent-personal's two containers (t3 and tailscale); the finished Jobs' Pods have no metrics.
    let agents = app(&reading, "agents");
    assert_close(agents.cpu_cores, Some(0.025_409_104));
    assert_close(agents.memory_bytes, Some((465_576.0 + 68_480.0) * KI));

    let argocd = app(&reading, "argocd");
    assert_close(argocd.cpu_cores, Some(0.018_229_598));
    assert_close(
        argocd.memory_bytes,
        Some((224_024.0 + 21_872.0 + 27_588.0 + 20_912.0 + 5_484.0 + 60_600.0 + 44_392.0) * KI),
    );

    // An App with no Pods uses nothing.
    assert_close(app(&reading, "gvisor").cpu_cores, Some(0.0));
}

#[test]
fn a_pod_shows_its_phase_readiness_restarts_and_memory_limit() {
    let reading = recording();

    let sandbox = app(&reading, "agents")
        .pods
        .iter()
        .find(|p| p.name == "agent-personal")
        .unwrap();
    assert_eq!(sandbox.phase, "Running");
    assert!(sandbox.ready);
    assert_eq!(sandbox.restarts, 0);
    assert_eq!(sandbox.memory_limit_bytes, Some(5 * 1024 * 1024 * 1024));
    assert_close(sandbox.memory_bytes, Some((465_576.0 + 68_480.0) * KI));

    let failed = app(&reading, "agents")
        .pods
        .iter()
        .find(|p| p.name == "github-token-1797106221-5pkhv")
        .unwrap();
    assert_eq!(failed.phase, "Failed");
    assert_eq!(failed.cpu_cores, None);
}

fn assert_close(actual: Option<f64>, expected: Option<f64>) {
    match (actual, expected) {
        (Some(a), Some(e)) => assert!((a - e).abs() < 1e-9, "{a} != {e}"),
        _ => assert_eq!(actual, expected),
    }
}
