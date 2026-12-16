//! The Kubernetes source: Argo CD Applications become **Apps**, each with its **Status**, its **Pods** and their
//! CPU and memory from metrics-server, and its **Volumes** (PersistentVolumeClaims) with their capacity.
//!
//! Split in two so the mapping can be tested without a cluster: [`KubeSource`] lists the objects from the API into
//! [`ClusterObjects`], and [`apps_from_cluster_objects`] turns those into Apps. The smoke test feeds recorded objects
//! of the same types into the same mapping.

mod client;
mod quantity;

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;

use k8s_openapi::api::core::v1::{PersistentVolumeClaim, Pod as KubePod};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{ObjectMeta, OwnerReference};
use serde::{Deserialize, Serialize};

pub use client::KubeSource;
pub use quantity::parse_quantity;

use super::SourceError;
use crate::level::Level;

/// What [`KubernetesSource::read`] returns: a future, boxed so the trait can be used as `dyn`.
pub type ReadFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, SourceError>> + Send + 'a>>;

/// Reads Apps from the Kubernetes API.
pub trait KubernetesSource: Send + Sync {
    /// Every App with its Status and Pods, as the cluster has them now.
    fn read(&self) -> ReadFuture<'_, KubernetesReading>;
}

/// One reading of the cluster: every App, and the Pods no App owns. This is also the snapshot the store keeps of
/// the Apps (see [`crate::store::Store::put_snapshot`]), so the overview and the App pages read the same thing.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct KubernetesReading {
    /// Every App, by name.
    pub apps: Vec<App>,
    /// Pods whose owner chain reaches no App's resources, such as the k3s system Pods, by namespace and name.
    pub unowned_pods: Vec<Pod>,
    /// Volumes no App owns, by namespace and name.
    #[serde(default)]
    pub unowned_volumes: Vec<Volume>,
    /// Why CPU and memory could not be read this round (metrics-server failed) while the rest was. Then every
    /// App's and Pod's CPU and memory are `None`.
    #[serde(skip)]
    pub usage_error: Option<SourceError>,
}

/// One Argo CD Application.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct App {
    /// The Application's name, such as `agents`.
    pub name: String,
    /// Argo CD's sync status, such as `Synced` or `OutOfSync`; `Unknown` when Argo CD reports none.
    pub sync: String,
    /// Argo CD's health status, such as `Healthy`, `Progressing` or `Degraded`; `Unknown` when it reports none.
    pub health: String,
    /// The App's Pods, in any namespace, by namespace and name.
    pub pods: Vec<Pod>,
    /// CPU in cores, summed over the Pods that have metrics. `None` when metrics could not be read.
    pub cpu_cores: Option<f64>,
    /// Memory in bytes (working set), summed like CPU.
    pub memory_bytes: Option<f64>,
    /// The App's Volumes, by namespace and name.
    #[serde(default)]
    pub volumes: Vec<Volume>,
}

/// One Volume: a PersistentVolumeClaim, as the cluster has it. How much of it is used is measured from its folder
/// on the Machine instead (see [`crate::sources::VolumeFolder`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Volume {
    pub namespace: String,
    /// The claim's name, such as `booker-data`.
    pub name: String,
    /// The capacity of the bound volume, or what the claim asks for while it is unbound; `None` when neither says.
    pub capacity_bytes: Option<u64>,
}

impl App {
    /// An App that isn't Synced and Healthy shows red.
    pub fn level(&self) -> Level {
        if self.sync == "Synced" && self.health == "Healthy" {
            Level::Normal
        } else {
            Level::Red
        }
    }
}

/// One Pod of an App (or an unowned one).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pod {
    /// The Pod's namespace: an App's Pods may be in several.
    pub namespace: String,
    pub name: String,
    /// `Pending`, `Running`, `Succeeded`, `Failed` or `Unknown`.
    pub phase: String,
    /// Every container is ready.
    pub ready: bool,
    /// Restarts, summed over the containers.
    pub restarts: u32,
    /// Why a container is waiting, such as `CrashLoopBackOff`, if one is.
    pub waiting_reason: Option<String>,
    /// CPU in cores from metrics-server; `None` when it has none for the Pod (finished Pods) or failed.
    pub cpu_cores: Option<f64>,
    /// Memory in bytes from metrics-server, like CPU.
    pub memory_bytes: Option<f64>,
    /// The memory limit, summed over the containers, when every container has one.
    pub memory_limit_bytes: Option<u64>,
}

impl Pod {
    /// A Pod that is crash-looping or not ready shows red, whatever its App's Status. A Pod that ran to completion
    /// (`Succeeded`, such as a finished Job's) is never ready and needn't be.
    pub fn level(&self) -> Level {
        let crash_looping = self.waiting_reason.as_deref() == Some("CrashLoopBackOff");
        if crash_looping || (!self.ready && self.phase != "Succeeded") {
            Level::Red
        } else {
            Level::Normal
        }
    }
}

/// The objects the mapping needs, as listed from the API (or recorded from it).
#[derive(Clone)]
pub struct ClusterObjects {
    /// Argo CD Applications, from every namespace.
    pub applications: Vec<Application>,
    /// Every Pod in the cluster.
    pub pods: Vec<KubePod>,
    /// Objects that may stand between a Pod and an App's resource: ReplicaSets, Jobs and Sandboxes.
    pub owners: Vec<Owner>,
    /// metrics-server's PodMetrics, or why they could not be listed.
    pub pod_metrics: Result<Vec<PodMetrics>, SourceError>,
    /// Every PersistentVolumeClaim in the cluster.
    pub claims: Vec<PersistentVolumeClaim>,
}

/// An Argo CD Application, as much of it as the dashboard reads.
#[derive(Clone, Debug, Deserialize)]
pub struct Application {
    pub metadata: ObjectMeta,
    #[serde(default)]
    pub status: Option<ApplicationStatus>,
}

/// An Application's status: its Status and what it deploys.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ApplicationStatus {
    #[serde(default)]
    pub sync: Option<StatusField>,
    #[serde(default)]
    pub health: Option<StatusField>,
    /// The resources the Application deploys.
    #[serde(default)]
    pub resources: Vec<ResourceRef>,
}

/// One half of an Application's Status, sync or health.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct StatusField {
    #[serde(default)]
    pub status: Option<String>,
}

/// A resource an Application deploys.
#[derive(Clone, Debug, Deserialize)]
pub struct ResourceRef {
    /// Empty or absent for the core group.
    #[serde(default)]
    pub group: Option<String>,
    pub kind: String,
    /// Absent for cluster-scoped resources.
    #[serde(default)]
    pub namespace: Option<String>,
    pub name: String,
}

/// An object that may own Pods or other owners: its kind and metadata (with its owner references).
#[derive(Clone, Debug, Deserialize)]
pub struct Owner {
    pub kind: String,
    pub metadata: ObjectMeta,
}

/// metrics-server's reading of one Pod.
#[derive(Clone, Debug, Deserialize)]
pub struct PodMetrics {
    pub metadata: ObjectMeta,
    #[serde(default)]
    pub containers: Vec<ContainerMetrics>,
}

/// metrics-server's reading of one container of a Pod.
#[derive(Clone, Debug, Deserialize)]
pub struct ContainerMetrics {
    pub name: String,
    /// `cpu` and `memory`, as Kubernetes quantities such as `1783776n` and `20548Ki`.
    #[serde(default)]
    pub usage: HashMap<String, String>,
}

/// How far up an owner chain to look before giving up, against cycles.
const MAX_OWNER_DEPTH: usize = 16;

/// Which object an owner reference or an App's resource names: group, kind, namespace (empty for cluster-scoped)
/// and name.
type ObjectKey = (String, String, String, String);

/// Link every Pod and every Volume to the App whose resources its owner chain reaches, and sum the Pods' metrics per
/// App.
///
/// A Pod's chain is followed from the Pod itself through each controller owner (Pod → ReplicaSet → Deployment,
/// Pod → Job → CronJob, Pod → Sandbox, …) until an object is one an Application lists in its status, matched on
/// group, kind, name and namespace. A Volume's is the same from its claim: a claim the App deploys itself is listed in
/// its status, and one made from a Sandbox's claim templates is owned by the Sandbox. A namespace alone never links
/// anything to an App.
pub fn apps_from_cluster_objects(objects: &ClusterObjects) -> KubernetesReading {
    let mut applications: Vec<&Application> = objects.applications.iter().collect();
    applications.sort_by(|a, b| name_of(&a.metadata).cmp(name_of(&b.metadata)));

    // Which App deploys each object. An object two Apps claim stays with the first by name.
    let mut deployed_by: HashMap<ObjectKey, usize> = HashMap::new();
    for (index, application) in applications.iter().enumerate() {
        for resource in application.status.iter().flat_map(|s| &s.resources) {
            let key = (
                resource.group.clone().unwrap_or_default(),
                resource.kind.clone(),
                resource.namespace.clone().unwrap_or_default(),
                resource.name.clone(),
            );
            deployed_by.entry(key).or_insert(index);
        }
    }
    let owners = OwnerIndex::new(&objects.owners);

    let metrics = objects
        .pod_metrics
        .as_ref()
        .ok()
        .map(|all| usage_by_pod(all));

    let mut pods_of: Vec<Vec<Pod>> = vec![Vec::new(); applications.len()];
    let mut unowned_pods = Vec::new();
    for kube_pod in &objects.pods {
        let namespace = namespace_of(&kube_pod.metadata);
        let name = name_of(&kube_pod.metadata);
        let usage = metrics.as_ref().and_then(|m| m.get(&(namespace, name)));
        let pod = pod(kube_pod, usage.copied());
        match owning_app("Pod", &kube_pod.metadata, &deployed_by, &owners) {
            Some(index) => pods_of[index].push(pod),
            None => unowned_pods.push(pod),
        }
    }

    let mut volumes_of: Vec<Vec<Volume>> = vec![Vec::new(); applications.len()];
    let mut unowned_volumes = Vec::new();
    for claim in &objects.claims {
        let volume = volume(claim);
        match owning_app(
            "PersistentVolumeClaim",
            &claim.metadata,
            &deployed_by,
            &owners,
        ) {
            Some(index) => volumes_of[index].push(volume),
            None => unowned_volumes.push(volume),
        }
    }

    let metrics_read = metrics.is_some();
    let apps = applications
        .iter()
        .zip(pods_of)
        .zip(volumes_of)
        .map(|((application, mut pods), mut volumes)| {
            pods.sort_by(|a, b| (&a.namespace, &a.name).cmp(&(&b.namespace, &b.name)));
            volumes.sort_by(|a, b| (&a.namespace, &a.name).cmp(&(&b.namespace, &b.name)));
            let sum = |of: fn(&Pod) -> Option<f64>| {
                metrics_read.then(|| pods.iter().filter_map(of).sum::<f64>())
            };
            let status = application.status.clone().unwrap_or_default();
            App {
                name: name_of(&application.metadata).to_string(),
                sync: status_text(status.sync),
                health: status_text(status.health),
                cpu_cores: sum(|p| p.cpu_cores),
                memory_bytes: sum(|p| p.memory_bytes),
                pods,
                volumes,
            }
        })
        .collect();
    unowned_pods.sort_by(|a: &Pod, b: &Pod| (&a.namespace, &a.name).cmp(&(&b.namespace, &b.name)));
    unowned_volumes
        .sort_by(|a: &Volume, b: &Volume| (&a.namespace, &a.name).cmp(&(&b.namespace, &b.name)));

    KubernetesReading {
        apps,
        unowned_pods,
        unowned_volumes,
        usage_error: objects.pod_metrics.as_ref().err().cloned(),
    }
}

/// CPU (cores) and memory (bytes) of a Pod, summed over its containers.
type PodUsage = (f64, f64);

/// Each Pod's usage, by namespace and name.
fn usage_by_pod(metrics: &[PodMetrics]) -> HashMap<(&str, &str), PodUsage> {
    let quantity = |c: &ContainerMetrics, resource: &str| {
        c.usage
            .get(resource)
            .and_then(|q| parse_quantity(q))
            .unwrap_or(0.0)
    };
    metrics
        .iter()
        .map(|m| {
            let usage = m.containers.iter().fold((0.0, 0.0), |(cpu, memory), c| {
                (cpu + quantity(c, "cpu"), memory + quantity(c, "memory"))
            });
            ((namespace_of(&m.metadata), name_of(&m.metadata)), usage)
        })
        .collect()
}

/// Owner objects, found by the uid an owner reference carries, or else by kind, namespace and name.
struct OwnerIndex<'a> {
    by_uid: HashMap<&'a str, &'a Owner>,
    by_name: HashMap<(&'a str, &'a str, &'a str), &'a Owner>,
}

impl<'a> OwnerIndex<'a> {
    fn new(owners: &'a [Owner]) -> Self {
        let mut index = Self {
            by_uid: HashMap::new(),
            by_name: HashMap::new(),
        };
        for owner in owners {
            if let Some(uid) = &owner.metadata.uid {
                index.by_uid.insert(uid, owner);
            }
            let key = (
                owner.kind.as_str(),
                namespace_of(&owner.metadata),
                name_of(&owner.metadata),
            );
            index.by_name.insert(key, owner);
        }
        index
    }

    /// The object `reference` names, looked for in `namespace` and among cluster-scoped objects.
    fn find(&self, reference: &OwnerReference, namespace: &str) -> Option<&'a Owner> {
        if let Some(owner) = self.by_uid.get(reference.uid.as_str()) {
            return Some(owner);
        }
        [namespace, ""].into_iter().find_map(|ns| {
            self.by_name
                .get(&(reference.kind.as_str(), ns, reference.name.as_str()))
                .copied()
        })
    }
}

/// The index of the App whose resources the owner chain of an object reaches, if any: the object itself, of core
/// `kind` (a Pod or a PersistentVolumeClaim) with `metadata`, or one of its owners.
fn owning_app(
    kind: &str,
    metadata: &ObjectMeta,
    deployed_by: &HashMap<ObjectKey, usize>,
    owners: &OwnerIndex,
) -> Option<usize> {
    let own_namespace = namespace_of(metadata).to_string();
    let own_key = (
        String::new(),
        kind.to_string(),
        own_namespace.clone(),
        name_of(metadata).to_string(),
    );
    if let Some(&app) = deployed_by.get(&own_key) {
        return Some(app);
    }
    let mut namespace = own_namespace;
    let mut references = metadata.owner_references.clone().unwrap_or_default();
    for _ in 0..MAX_OWNER_DEPTH {
        let reference = references
            .iter()
            .find(|r| r.controller == Some(true))
            .or_else(|| references.first())?
            .clone();
        // An owner is in its dependent's namespace, or cluster-scoped.
        let group = group_of(&reference.api_version).to_string();
        let keys = [
            (
                group.clone(),
                reference.kind.clone(),
                namespace.clone(),
                reference.name.clone(),
            ),
            (
                group,
                reference.kind.clone(),
                String::new(),
                reference.name.clone(),
            ),
        ];
        if let Some(&app) = keys.iter().find_map(|k| deployed_by.get(k)) {
            return Some(app);
        }
        let owner = owners.find(&reference, &namespace)?;
        namespace = namespace_of(&owner.metadata).to_string();
        references = owner.metadata.owner_references.clone().unwrap_or_default();
    }
    None
}

/// The Pod as the dashboard shows it, with its usage from metrics-server if it has any.
fn pod(pod: &KubePod, usage: Option<PodUsage>) -> Pod {
    let status = pod.status.clone().unwrap_or_default();
    let containers = status.container_statuses.unwrap_or_default();
    let limits: Option<Vec<u64>> = pod
        .spec
        .iter()
        .flat_map(|s| &s.containers)
        .map(|c| {
            let limit = c.resources.as_ref()?.limits.as_ref()?.get("memory")?;
            parse_quantity(&limit.0).map(|bytes| bytes as u64)
        })
        .collect();
    Pod {
        namespace: namespace_of(&pod.metadata).to_string(),
        name: name_of(&pod.metadata).to_string(),
        phase: status.phase.unwrap_or_else(|| "Unknown".into()),
        ready: !containers.is_empty() && containers.iter().all(|c| c.ready),
        restarts: containers
            .iter()
            .map(|c| u32::try_from(c.restart_count).unwrap_or(0))
            .sum(),
        waiting_reason: containers
            .iter()
            .find_map(|c| c.state.as_ref()?.waiting.as_ref()?.reason.clone()),
        cpu_cores: usage.map(|(cpu, _)| cpu),
        memory_bytes: usage.map(|(_, memory)| memory),
        memory_limit_bytes: limits.filter(|l| !l.is_empty()).map(|l| l.iter().sum()),
    }
}

/// The Volume a claim is: its capacity from its status once bound, or from its request before.
fn volume(claim: &PersistentVolumeClaim) -> Volume {
    let storage = |quantities: Option<
        &std::collections::BTreeMap<
            String,
            k8s_openapi::apimachinery::pkg::api::resource::Quantity,
        >,
    >| {
        quantities?
            .get("storage")
            .and_then(|q| parse_quantity(&q.0))
            .map(|bytes| bytes as u64)
    };
    let bound = claim
        .status
        .as_ref()
        .and_then(|s| storage(s.capacity.as_ref()));
    let requested = claim
        .spec
        .as_ref()
        .and_then(|s| storage(s.resources.as_ref()?.requests.as_ref()));
    Volume {
        namespace: namespace_of(&claim.metadata).to_string(),
        name: name_of(&claim.metadata).to_string(),
        capacity_bytes: bound.or(requested),
    }
}

/// The group of an `apiVersion` such as `apps/v1`; empty for the core group's `v1`.
fn group_of(api_version: &str) -> &str {
    api_version.rsplit_once('/').map_or("", |(group, _)| group)
}

fn name_of(metadata: &ObjectMeta) -> &str {
    metadata.name.as_deref().unwrap_or_default()
}

fn namespace_of(metadata: &ObjectMeta) -> &str {
    metadata.namespace.as_deref().unwrap_or_default()
}

/// A Status half as shown: `Unknown` when Argo CD reports none.
fn status_text(field: Option<StatusField>) -> String {
    field
        .and_then(|f| f.status)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Unknown".into())
}
