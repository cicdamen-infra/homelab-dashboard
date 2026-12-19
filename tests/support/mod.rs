//! Seam 1 harness: the whole app in-process, with fake Sources, an in-memory store and a manual clock.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use homelab_dashboard::Dashboard;
use homelab_dashboard::clock::ManualClock;
use homelab_dashboard::sources::{
    ClusterObjects, CoreTemperature, CpuTemperature, DiskThroughput, DriveHealth, ERROR_COUNTERS,
    ErrorCounter, FilesystemSpace, KubernetesReading, KubernetesSource, LibvirtSource, LoadAverage,
    MachineReading, MachineSource, Memory, NetworkInterface, NetworkThroughput, PowerEstimate,
    ReadFuture, RootBreakdown, SelfAssessment, SmartSource, SourceError, Sources, StorageSource,
    StorageSpace, Swap, UsageDetail, Vm, VolumeFolder, apps_from_cluster_objects,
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

/// A Storage source that returns whatever the test last told it to. Its breakdown can be held up until the test
/// lets it go, like a folder walk that takes long.
pub struct FakeStorage {
    space: Mutex<Result<StorageSpace, SourceError>>,
    breakdown: Mutex<Result<RootBreakdown, SourceError>>,
    hold: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl FakeStorage {
    pub fn set_space(&self, next: Result<StorageSpace, SourceError>) {
        *self.space.lock().unwrap() = next;
    }

    pub fn set_breakdown(&self, next: Result<RootBreakdown, SourceError>) {
        *self.breakdown.lock().unwrap() = next;
    }

    /// Hold up the next breakdown until the returned sender sends (or is dropped).
    pub fn hold_breakdown(&self) -> std::sync::mpsc::Sender<()> {
        let (release, held) = std::sync::mpsc::channel();
        *self.hold.lock().unwrap() = Some(held);
        release
    }
}

impl StorageSource for FakeStorage {
    fn space(&self) -> Result<StorageSpace, SourceError> {
        self.space.lock().unwrap().clone()
    }

    fn breakdown(&self) -> Result<RootBreakdown, SourceError> {
        let held = self.hold.lock().unwrap().take();
        if let Some(held) = held {
            let _ = held.recv();
        }
        self.breakdown.lock().unwrap().clone()
    }
}

/// A filesystem of `total` bytes with `used` in use and the rest free (none reserved for root).
pub fn filesystem(mount: &str, used: u64, total: u64) -> FilesystemSpace {
    FilesystemSpace {
        mount: mount.into(),
        total_bytes: total,
        used_bytes: used,
        free_bytes: total - used,
    }
}

/// `/` 40% full of 100 GiB, `/boot` 25% of 2 GiB, `/boot/efi` 1% of 1 GiB, and 348 GiB unallocated.
pub fn storage_space() -> StorageSpace {
    StorageSpace {
        filesystems: vec![
            filesystem("/", 40 * GIB, 100 * GIB),
            filesystem("/boot", GIB / 2, 2 * GIB),
            filesystem("/boot/efi", GIB / 100, GIB),
        ],
        unallocated_bytes: Ok(348 * GIB),
    }
}

/// `/` filled by 19 GiB of images, 2 GiB of Volumes, half a GiB of logs and 18.5 GiB of other.
pub fn breakdown() -> RootBreakdown {
    RootBreakdown {
        images_bytes: 19 * GIB,
        volumes_bytes: 2 * GIB,
        logs_bytes: GIB / 2,
        other_bytes: 18 * GIB + GIB / 2,
        volume_folders: Vec::new(),
    }
}

/// A libvirt source that returns whatever the test last told it to: no VMs at first.
pub struct FakeLibvirt(Mutex<Result<Vec<Vm>, SourceError>>);

impl FakeLibvirt {
    pub fn set(&self, next: Result<Vec<Vm>, SourceError>) {
        *self.0.lock().unwrap() = next;
    }
}

impl LibvirtSource for FakeLibvirt {
    fn read(&self) -> Result<Vec<Vm>, SourceError> {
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
        claims: Vec::new(),
    }
}

/// A bound PersistentVolumeClaim of `capacity` (a Kubernetes quantity), owned by `owner` (`apiVersion`, kind, name)
/// if it has one, as a Sandbox's claims are.
pub fn claim(
    namespace: &str,
    name: &str,
    capacity: &str,
    owner: Option<(&str, &str, &str)>,
) -> k8s_openapi::api::core::v1::PersistentVolumeClaim {
    let owners: Vec<_> = owner.into_iter().map(owner_reference).collect();
    from_json(serde_json::json!({
        "metadata": {"namespace": namespace, "name": name, "ownerReferences": owners},
        "spec": {"resources": {"requests": {"storage": capacity}}},
        "status": {"phase": "Bound", "capacity": {"storage": capacity}},
    }))
}

/// A Volume's local-path folder, as the Storage source measures it.
pub fn volume_folder(namespace: &str, claim: &str, used_bytes: u64) -> VolumeFolder {
    VolumeFolder {
        namespace: namespace.into(),
        claim: claim.into(),
        used_bytes,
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

pub fn from_json<T: serde::de::DeserializeOwned>(json: serde_json::Value) -> T {
    serde_json::from_value(json).unwrap()
}

/// A SMART source that returns whatever the test last told it to.
pub struct FakeSmart(Mutex<Result<DriveHealth, SourceError>>);

impl FakeSmart {
    pub fn set(&self, next: Result<DriveHealth, SourceError>) {
        *self.0.lock().unwrap() = next;
    }
}

impl SmartSource for FakeSmart {
    fn read(&self) -> Result<DriveHealth, SourceError> {
        self.0.lock().unwrap().clone()
    }
}

/// A healthy SSD at 41 °C, with every error counter at 0.
pub fn drive_health() -> DriveHealth {
    DriveHealth {
        read_at: start(),
        self_assessment: SelfAssessment::Passed,
        temperature_celsius: Some(41.0),
        power_on_hours: Some(15468.0),
        remaining_life_percent: Some(100.0),
        error_counters: ERROR_COUNTERS
            .iter()
            .map(|&(attribute, _)| ErrorCounter {
                attribute,
                count: 0,
            })
            .collect(),
    }
}

pub struct Harness {
    pub app: Dashboard,
    pub clock: Arc<ManualClock>,
    pub machine: Arc<FakeMachine>,
    pub kubernetes: Arc<FakeKubernetes>,
    pub storage: Arc<FakeStorage>,
    pub smart: Arc<FakeSmart>,
    pub libvirt: Arc<FakeLibvirt>,
}

pub fn start() -> Timestamp {
    "2026-12-12T18:00:00Z".parse().unwrap()
}

pub fn harness() -> Harness {
    let smart = Arc::new(FakeSmart(Mutex::new(Ok(drive_health()))));
    harness_reading_smart(smart.clone(), smart, Arc::new(ManualClock::new(start())))
}

/// A harness whose SMART source is `source`, such as the real file source, instead of its [`FakeSmart`] (which is
/// then not asked). `clock` is the harness's clock, for a source that needs one too.
pub fn harness_with_smart(
    source: impl FnOnce(Arc<ManualClock>) -> Arc<dyn SmartSource>,
) -> Harness {
    let clock = Arc::new(ManualClock::new(start()));
    let fake = Arc::new(FakeSmart(Mutex::new(Ok(drive_health()))));
    harness_reading_smart(fake, source(clock.clone()), clock)
}

fn harness_reading_smart(
    fake: Arc<FakeSmart>,
    source: Arc<dyn SmartSource>,
    clock: Arc<ManualClock>,
) -> Harness {
    let machine = Arc::new(FakeMachine(Mutex::new(Ok(reading(
        Some(12.5),
        11 * GIB,
        7 * GIB,
    )))));
    let kubernetes = Arc::new(FakeKubernetes(Mutex::new(Ok(empty_cluster()))));
    let storage = Arc::new(FakeStorage {
        space: Mutex::new(Ok(storage_space())),
        breakdown: Mutex::new(Ok(breakdown())),
        hold: Mutex::new(None),
    });
    let libvirt = Arc::new(FakeLibvirt(Mutex::new(Ok(Vec::new()))));
    let app = Dashboard::new(
        Sources {
            machine: machine.clone(),
            kubernetes: kubernetes.clone(),
            storage: storage.clone(),
            smart: source,
            libvirt: libvirt.clone(),
        },
        Store::in_memory().unwrap(),
        clock.clone(),
    );
    Harness {
        app,
        clock,
        machine,
        kubernetes,
        storage,
        smart: fake,
        libvirt,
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
    // A sparkline's figure is a meter or a tile (`class="sparkline meter"`); both carry the label and value alike.
    let figure = page
        .split("<figure class=\"sparkline")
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

/// One cell of the overview's Headline, found by its label.
#[derive(Debug, PartialEq)]
pub struct HeadlineCell {
    /// The value it shows, as the owner reads it.
    pub value: String,
    /// Its colour: `normal`, `amber` or `red`, or `unavailable` when its Source failed.
    pub level: String,
    /// The line under the value, if any.
    pub sub: Option<String>,
    /// Where it links to.
    pub href: String,
    /// Why its Source failed, shown on hover, when it is unavailable.
    pub reason: Option<String>,
}

/// The Headline cell labelled `label` on `page`, if there is one.
pub fn headline_cell(page: &str, label: &str) -> Option<HeadlineCell> {
    let headline = page
        .split("<nav class=\"headline\"")
        .nth(1)?
        .split("</nav>")
        .next()?;
    let cell = headline
        .split("<a class=\"headline-cell\"")
        .skip(1)
        .find(|c| c.contains(&format!("<span class=\"label\">{label}<")))?;
    let attribute = |name: &str| {
        cell.split_once('>')
            .unwrap()
            .0
            .split(&format!("{name}=\""))
            .nth(1)
            .map(|rest| rest.split('"').next().unwrap().to_string())
    };
    let text_after = |marker: &str| {
        cell.split(marker)
            .nth(1)
            .and_then(|rest| rest.split_once('>'))
            .map(|(_, rest)| rest.split('<').next().unwrap().to_string())
    };
    Some(HeadlineCell {
        value: text_after("<span class=\"value")?,
        level: attribute("data-level")?,
        sub: text_after("<span class=\"sub\""),
        href: attribute("href")?,
        reason: attribute("title"),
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

/// The section of `page` headed `heading` (as text, or as a link): everything up to the next section.
pub fn section<'a>(page: &'a str, heading: &str) -> Option<&'a str> {
    let start = page
        .find(&format!(">{heading}</h3>"))
        .or_else(|| page.find(&format!(">{heading}</a></h3>")))?;
    let rest = &page[start..];
    Some(rest.split("</section>").next().unwrap())
}
