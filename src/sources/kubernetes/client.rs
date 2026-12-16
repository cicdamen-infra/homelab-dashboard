//! The real Kubernetes source: lists the objects the mapping needs from the API, read-only, each round.

use std::time::Duration;

use k8s_openapi::api::apps::v1::ReplicaSet;
use k8s_openapi::api::batch::v1::Job;
use k8s_openapi::api::core::v1::{PersistentVolumeClaim, Pod};
use kube::api::{ApiResource, DynamicObject, GroupVersionKind, ListParams, ObjectList};
use kube::{Api, Client, Config};
use serde::de::DeserializeOwned;

use super::{
    ClusterObjects, KubernetesReading, KubernetesSource, Owner, PodMetrics, ReadFuture,
    apps_from_cluster_objects,
};
use crate::sources::SourceError;

/// How long one API call may take before the round gives up on it.
const API_TIMEOUT: Duration = Duration::from_secs(8);

/// Reads the cluster through the API, with the Pod's ServiceAccount (in-cluster config). Only lists: it never
/// writes. Needs the read-only ClusterRole homelab-k3s grants the dashboard.
pub struct KubeSource {
    client: Result<Client, SourceError>,
}

impl KubeSource {
    /// A source using the Pod's ServiceAccount token and the API server address Kubernetes gives every Pod. When
    /// not running in a cluster, every read fails with the reason, and only the Apps show as unavailable.
    pub fn in_cluster() -> Self {
        let client = Config::incluster()
            .map_err(|e| SourceError(format!("no in-cluster Kubernetes config: {e}")))
            .and_then(|mut config| {
                config.connect_timeout = Some(API_TIMEOUT);
                config.read_timeout = Some(API_TIMEOUT);
                Client::try_from(config)
                    .map_err(|e| SourceError(format!("cannot make a Kubernetes client: {e}")))
            });
        Self { client }
    }

    /// List everything the mapping needs, all at once.
    async fn list_objects(&self) -> Result<ClusterObjects, SourceError> {
        let client = self.client.clone()?;
        let applications = dynamic_api(
            &client,
            "argoproj.io",
            "v1alpha1",
            "Application",
            "applications",
        );
        let sandboxes = dynamic_api(
            &client,
            "agents.x-k8s.io",
            "v1beta1",
            "Sandbox",
            "sandboxes",
        );
        let pod_metrics = dynamic_api(&client, "metrics.k8s.io", "v1beta1", "PodMetrics", "pods");
        let lp = ListParams::default();
        let pods = Api::<Pod>::all(client.clone());
        let replica_sets = Api::<ReplicaSet>::all(client.clone());
        let jobs = Api::<Job>::all(client.clone());
        let claims = Api::<PersistentVolumeClaim>::all(client.clone());

        let (applications, pods, replica_sets, jobs, sandboxes, pod_metrics, claims) = tokio::join!(
            applications.list(&lp),
            pods.list(&lp),
            replica_sets.list_metadata(&lp),
            jobs.list_metadata(&lp),
            sandboxes.list_metadata(&lp),
            pod_metrics.list(&lp),
            claims.list(&lp),
        );

        let mut owners = Vec::new();
        for (kind, list) in [
            (
                "ReplicaSet",
                replica_sets
                    .map(metadata_of)
                    .map_err(failed("ReplicaSets"))?,
            ),
            ("Job", jobs.map(metadata_of).map_err(failed("Jobs"))?),
            // Without the Sandbox CRD there are no Sandboxes, which is no reason to fail.
            (
                "Sandbox",
                match sandboxes {
                    Err(kube::Error::Api(e)) if e.code == 404 => Vec::new(),
                    other => other.map(metadata_of).map_err(failed("Sandboxes"))?,
                },
            ),
        ] {
            owners.extend(list.into_iter().map(|metadata| Owner {
                kind: kind.to_string(),
                metadata,
            }));
        }

        Ok(ClusterObjects {
            applications: convert(applications.map_err(failed("Argo CD Applications"))?)?,
            pods: pods.map_err(failed("Pods"))?.items,
            claims: claims.map_err(failed("PersistentVolumeClaims"))?.items,
            owners,
            // metrics-server failing only costs the CPU and memory; the Apps and their Statuses still show.
            pod_metrics: pod_metrics
                .map_err(failed("PodMetrics"))
                .and_then(convert::<PodMetrics>),
        })
    }
}

impl KubernetesSource for KubeSource {
    fn read(&self) -> ReadFuture<'_, KubernetesReading> {
        Box::pin(async move {
            let objects = self.list_objects().await?;
            Ok(apps_from_cluster_objects(&objects))
        })
    }
}

/// An API for a resource without a typed binding (Argo CD Applications, Sandboxes, PodMetrics), in every namespace.
fn dynamic_api(
    client: &Client,
    group: &str,
    version: &str,
    kind: &str,
    plural: &str,
) -> Api<DynamicObject> {
    let resource =
        ApiResource::from_gvk_with_plural(&GroupVersionKind::gvk(group, version, kind), plural);
    Api::all_with(client.clone(), &resource)
}

/// The metadata of a metadata-only list's items.
fn metadata_of<K: Clone>(
    list: ObjectList<kube::core::PartialObjectMeta<K>>,
) -> Vec<k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta> {
    list.items.into_iter().map(|item| item.metadata).collect()
}

/// Dynamic objects as the typed objects the mapping reads, through their JSON.
fn convert<T: DeserializeOwned>(list: ObjectList<DynamicObject>) -> Result<Vec<T>, SourceError> {
    list.items
        .into_iter()
        .map(|object| {
            let name = object.metadata.name.clone().unwrap_or_default();
            serde_json::to_value(object)
                .and_then(serde_json::from_value)
                .map_err(|e| SourceError(format!("cannot read {name}: {e}")))
        })
        .collect()
}

/// Turn a failed list of `what` into the Source's error.
fn failed(what: &'static str) -> impl Fn(kube::Error) -> SourceError {
    move |e| SourceError(format!("cannot list {what}: {e}"))
}
