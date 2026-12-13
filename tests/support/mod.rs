//! Seam 1 harness: the whole app in-process, with fake Sources, an in-memory store and a manual clock.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use homelab_dashboard::Dashboard;
use homelab_dashboard::clock::ManualClock;
use homelab_dashboard::sources::{
    ClusterObjects, CoreTemperature, CpuTemperature, DiskThroughput, KubernetesReading,
    KubernetesSource, LoadAverage, MachineReading, MachineSource, Memory, NetworkInterface,
    NetworkThroughput, PowerEstimate, ReadFuture, SourceError, Sources, Swap, UsageDetail,
    apps_from_cluster_objects,
};
use homelab_dashboard::store::Store;
use http_body_util::BodyExt;
use jiff::Timestamp;
use tower::ServiceExt;

pub const GIB: u64 = 1024 * 1024 * 1024;

/// A Machine source that returns whatever the test last told it to.
pub struct FakeMachine(Mutex<Result<MachineReading, SourceError>>);

impl FakeMachine {
    pub fn set(&self, next: Result<MachineReading, SourceError>) {
        *self.0.lock().unwrap() = next;
    }
}

impl MachineSource for FakeMachine {
    fn read(&self) -> Result<MachineReading, SourceError> {
        self.0.lock().unwrap().clone()
    }
}

pub fn reading(cpu_percent: Option<f64>, total: u64, available: u64) -> MachineReading {
    MachineReading {
        cpu_percent,
        memory: Memory {
            total_bytes: total,
            available_bytes: available,
        },
        usage: usage(),
        temperature: Ok(temperature(52.0)),
        power: Ok(power()),
    }
}

/// A full Usage, with values unlike any other in [`reading`] so each can be found on the page.
pub fn usage() -> UsageDetail {
    UsageDetail {
        per_core_cpu_percent: Some(vec![11.0, 22.0, 33.0, 44.0]),
        load_average: Some(LoadAverage {
            one: 0.42,
            five: 0.73,
            fifteen: 1.05,
        }),
        swap: Some(Swap {
            used_bytes: GIB / 2,
            total_bytes: 2 * GIB,
        }),
        uptime: Some(Duration::from_secs(3 * 86_400 + 4 * 3_600 + 5 * 60)),
        network: vec![
            interface("br0", 1_536_000.0, 256_000.0),
            interface("tailscale0", 2_048.0, 512.0),
        ],
        disk_io: Some(DiskThroughput {
            read_bytes_per_second: 3.0 * 1024.0 * 1024.0,
            write_bytes_per_second: 768.0 * 1024.0,
        }),
    }
}

pub fn interface(name: &str, in_bytes: f64, out_bytes: f64) -> NetworkInterface {
    NetworkInterface {
        name: name.into(),
        throughput: Some(NetworkThroughput {
            in_bytes_per_second: in_bytes,
            out_bytes_per_second: out_bytes,
        }),
    }
}

/// CPU Temperature with the package at `package_celsius` and four cooler cores.
pub fn temperature(package_celsius: f64) -> CpuTemperature {
    CpuTemperature {
        package_celsius,
        cores: (0..4)
            .map(|i| CoreTemperature {
                label: format!("Core {i}"),
                celsius: 45.0 + f64::from(i),
            })
            .collect(),
    }
}

pub fn power() -> PowerEstimate {
    PowerEstimate {
        package_watts: Some(6.4),
        core_watts: Some(3.5),
        uncore_watts: Some(1.8),
    }
}

/// A Kubernetes source that stands in for the API: it returns whatever cluster objects the test last gave it, turned
/// into Apps by the real mapping. An empty cluster until told otherwise.
pub struct FakeKubernetes(Mutex<Result<ClusterObjects, SourceError>>);

impl FakeKubernetes {
    pub fn set(&self, next: Result<ClusterObjects, SourceError>) {
        *self.0.lock().unwrap() = next;
    }
}

impl KubernetesSource for FakeKubernetes {
    fn read(&self) -> ReadFuture<'_, KubernetesReading> {
        let objects = self.0.lock().unwrap().clone();
        Box::pin(async move { objects.map(|o| apps_from_cluster_objects(&o)) })
    }
}

pub fn empty_cluster() -> ClusterObjects {
    ClusterObjects {
        applications: Vec::new(),
        pods: Vec::new(),
        owners: Vec::new(),
        pod_metrics: Ok(Vec::new()),
    }
}

/// An Argo CD Application with its Status, deploying `resources`: (`apiVersion`, kind, namespace, name), with
/// namespace `""` for a cluster-scoped resource.
pub fn application(
    name: &str,
    sync: &str,
    health: &str,
    resources: &[(&str, &str, &str, &str)],
) -> homelab_dashboard::sources::Application {
    let resources: Vec<_> = resources
        .iter()
        .map(|(api_version, kind, namespace, name)| {
            let (group, version) = api_version.rsplit_once('/').unwrap_or(("", api_version));
            serde_json::json!({
                "group": (!group.is_empty()).then_some(group),
                "version": version,
                "kind": kind,
                "namespace": (!namespace.is_empty()).then_some(namespace),
                "name": name,
            })
        })
        .collect();
    from_json(serde_json::json!({
        "metadata": {"name": name, "namespace": "argocd"},
        "status": {"sync": {"status": sync}, "health": {"status": health}, "resources": resources},
    }))
}

/// A running, ready Pod owned (as controller) by `owner`: (`apiVersion`, kind, name). Its owner reference carries
/// the uid `uid-<kind>-<name>`, as [`owner`] gives its objects.
pub fn pod(
    namespace: &str,
    name: &str,
    owner: (&str, &str, &str),
) -> k8s_openapi::api::core::v1::Pod {
    from_json(serde_json::json!({
        "metadata": {"namespace": namespace, "name": name, "ownerReferences": [owner_reference(owner)]},
        "spec": {"containers": [{"name": "main"}]},
        "status": {"phase": "Running", "containerStatuses": [{
            "name": "main", "ready": true, "restartCount": 0, "image": "x", "imageID": "x",
        }]},
    }))
}

/// An object between a Pod and an App's resource, such as a ReplicaSet, itself owned by `owner`.
pub fn owner(
    kind: &str,
    namespace: &str,
    name: &str,
    owner: (&str, &str, &str),
) -> homelab_dashboard::sources::Owner {
    from_json(serde_json::json!({
        "kind": kind,
        "metadata": {
            "namespace": namespace, "name": name, "uid": format!("uid-{kind}-{name}"),
            "ownerReferences": [owner_reference(owner)],
        },
    }))
}

fn owner_reference((api_version, kind, name): (&str, &str, &str)) -> serde_json::Value {
    serde_json::json!({
        "apiVersion": api_version, "kind": kind, "name": name, "controller": true,
        "uid": format!("uid-{kind}-{name}"),
    })
}

/// metrics-server's reading of a Pod with one container using `cpu` and `memory` (Kubernetes quantities).
pub fn pod_metrics(
    namespace: &str,
    name: &str,
    cpu: &str,
    memory: &str,
) -> homelab_dashboard::sources::PodMetrics {
    from_json(serde_json::json!({
        "metadata": {"namespace": namespace, "name": name},
        "containers": [{"name": "main", "usage": {"cpu": cpu, "memory": memory}}],
    }))
}

fn from_json<T: serde::de::DeserializeOwned>(json: serde_json::Value) -> T {
    serde_json::from_value(json).unwrap()
}

pub struct Harness {
    pub app: Dashboard,
    pub clock: Arc<ManualClock>,
    pub machine: Arc<FakeMachine>,
    pub kubernetes: Arc<FakeKubernetes>,
}

pub fn start() -> Timestamp {
    "2026-12-12T18:00:00Z".parse().unwrap()
}

pub fn harness() -> Harness {
    let clock = Arc::new(ManualClock::new(start()));
    let machine = Arc::new(FakeMachine(Mutex::new(Ok(reading(
        Some(12.5),
        11 * GIB,
        7 * GIB,
    )))));
    let kubernetes = Arc::new(FakeKubernetes(Mutex::new(Ok(empty_cluster()))));
    let app = Dashboard::new(
        Sources {
            machine: machine.clone(),
            kubernetes: kubernetes.clone(),
        },
        Store::in_memory().unwrap(),
        clock.clone(),
    );
    Harness {
        app,
        clock,
        machine,
        kubernetes,
    }
}

pub async fn get(app: &Dashboard, path: &str) -> (StatusCode, String) {
    let response = app
        .router()
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

/// GET a JSON endpoint; the body is parsed only when the status is 200.
pub async fn get_json(app: &Dashboard, path: &str) -> (StatusCode, serde_json::Value) {
    let (status, body) = get(app, path).await;
    let json = if status == StatusCode::OK {
        serde_json::from_str(&body).unwrap_or_else(|e| panic!("not JSON ({e}): {body}"))
    } else {
        serde_json::Value::Null
    };
    (status, json)
}

/// Collect one round with the Machine's CPU at `cpu_percent`, then move the clock on by `then`.
pub async fn collect_cpu(h: &Harness, cpu_percent: f64, then: jiff::SignedDuration) {
    h.machine
        .set(Ok(reading(Some(cpu_percent), 11 * GIB, 7 * GIB)));
    h.app.collect_once().await;
    h.clock.advance(then);
}

/// One sparkline on a page, found by its label.
#[derive(Debug)]
pub struct Sparkline {
    /// The value shown beside it, as the owner reads it.
    pub value: String,
    /// Its colour: `normal`, `amber` or `red`.
    pub level: String,
    /// Where its chart gets its data, unescaped.
    pub src: String,
}

/// The sparkline labelled `label` on `page`, if there is one.
pub fn sparkline(page: &str, label: &str) -> Option<Sparkline> {
    let figure = page
        .split("<figure class=\"sparkline\">")
        .skip(1)
        .map(|f| f.split("</figure>").next().unwrap())
        .find(|f| f.contains(&format!("<span class=\"label\">{label}</span>")))?;
    let after = |marker: &str| {
        figure
            .split(marker)
            .nth(1)
            .map(|rest| rest.split('"').next().unwrap().to_string())
    };
    let value = figure
        .split("<span class=\"value")
        .nth(1)?
        .split_once('>')?
        .1
        .split('<')
        .next()?
        .to_string();
    Some(Sparkline {
        value,
        level: after("data-level=\"")?,
        src: after("data-src=\"")?.replace("&amp;", "&"),
    })
}

/// Check that `label` shows `value` in the section headed `heading` of `page`, with a sparkline whose data is the
/// Machine Series `metric`, served by the JSON API with one point. Returns that Series as served.
pub async fn assert_machine_series_shown(
    app: &Dashboard,
    page: &str,
    (heading, label, value, metric): (&str, &str, &str, &str),
) -> serde_json::Value {
    let section = section(page, heading).unwrap_or_else(|| panic!("no {heading} section: {page}"));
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
    let (status, series) = get_json(app, &shown.src).await;
    assert_eq!(status, StatusCode::OK, "{metric}");
    assert_eq!(series["label"], label, "{metric}");
    assert_eq!(series["v"].as_array().unwrap().len(), 1, "{metric}");
    series
}

/// The section of `page` headed `heading`: everything up to the next section.
pub fn section<'a>(page: &'a str, heading: &str) -> Option<&'a str> {
    let start = page.find(&format!(">{heading}</h3>"))?;
    let rest = &page[start..];
    Some(rest.split("</section>").next().unwrap())
}
