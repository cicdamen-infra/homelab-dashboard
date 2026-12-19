//! Homelab dashboard: a read-only status page for the homelab. See `GLOSSARY.md` for the terms used here.

pub mod clock;
mod explain;
pub mod level;
mod login;
pub mod series;
pub mod sources;
pub mod store;
pub mod vms;
mod web;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use clock::Clock;
use jiff::{SignedDuration, Timestamp};
pub use login::Login;
use series::Section;
use sources::{
    DriveHealth, KubernetesReading, MachineReading, RootBreakdown, SourceError, Sources,
    StorageSpace,
};
use store::{
    APPS_SNAPSHOT, KUBERNETES, MACHINE, SMART, SMART_POSITIONS_FROM, Store, StoreError,
    VOLUME_FOLDERS_SNAPSHOT, app_subject, section_source, volume_subject,
};
use vms::{LIBVIRT, VMS_SNAPSHOT, VmListing, vm_subject};

/// How often the collector asks every Source for readings.
pub const COLLECT_EVERY: Duration = Duration::from_secs(10);

/// How often the slow measurements run: those that walk large folders, such as what fills `/`. They run in a task
/// of their own, so however long one takes, collector rounds go on every [`COLLECT_EVERY`].
///
/// Hourly, as each walk fills the kernel's cache of the files it visits (dentries and inodes), which is charged to
/// the Pod's memory: walked every 10 minutes, that cache outgrew a 128 MiB limit and got the Pod OOM-killed.
pub const SLOW_EVERY: Duration = Duration::from_secs(60 * 60);

/// How old the last slow measurement may get before rounds stop showing it and say why: three missed runs.
const SLOW_STALE_AFTER: SignedDuration = SignedDuration::from_secs(3 * SLOW_EVERY.as_secs() as i64);

/// The dashboard: the collector, the store and the web server, sharing one state. (Not an **App**: in the glossary
/// that is an Argo CD Application the dashboard shows.)
#[derive(Clone)]
pub struct Dashboard {
    shared: Arc<Shared>,
    /// The username and password the web server asks for, if any.
    login: Option<Arc<Login>>,
}

/// What the collector and the web server share.
pub(crate) struct Shared {
    pub(crate) sources: Sources,
    pub(crate) store: Store,
    pub(crate) clock: Arc<dyn Clock>,
    /// When the last collector round finished, for the health endpoint. Not persisted: after a restart the dashboard
    /// is unhealthy until its first round.
    pub(crate) last_round: Mutex<Option<Timestamp>>,
    /// The latest measurement of what fills `/`. Written by the slow measurements, read by every round, which
    /// records it with its other readings. Not persisted: after a restart it is empty until the first measurement
    /// finishes.
    pub(crate) latest_breakdown: Mutex<Option<Measurement<RootBreakdown>>>,
}

/// The result of a slow measurement, and when it finished.
#[derive(Clone)]
pub(crate) struct Measurement<T> {
    pub(crate) at: Timestamp,
    pub(crate) result: Result<T, SourceError>,
}

impl Dashboard {
    pub fn new(sources: Sources, store: Store, clock: Arc<dyn Clock>) -> Self {
        Self {
            shared: Arc::new(Shared {
                sources,
                store,
                clock,
                last_round: Mutex::new(None),
                latest_breakdown: Mutex::new(None),
            }),
            login: None,
        }
    }

    /// The dashboard with its pages and JSON API behind `login` (the health endpoint stays open).
    pub fn with_login(self, login: Login) -> Self {
        Self {
            login: Some(Arc::new(login)),
            ..self
        }
    }

    /// One collector round: ask every Source for readings, all at once, and store each Source's as soon as it
    /// answers; then run the history job (averaging and cleanup), so history follows the clock without a timer of
    /// its own. A Source that takes longer than [`SOURCE_TIMEOUT`] is recorded as unavailable for the round (its
    /// late answer is dropped), so a hung one can't hold up the others or the next round. A round whose readings can't be stored is reported; it doesn't
    /// count as finished, so the health endpoint notices if that keeps happening.
    pub async fn collect_once(&self) {
        let at = self.shared.clock.now();
        let (machine, kubernetes, smart, libvirt) = tokio::join!(
            self.collect_machine(at),
            self.collect_kubernetes(at),
            self.collect_smart(at),
            self.collect_libvirt(at),
        );
        let stored = [
            ("Machine", machine),
            ("Kubernetes", kubernetes),
            ("SMART", smart),
            ("libvirt", libvirt),
        ]
        .into_iter()
        .fold(true, |stored, (source, result)| match result {
            Ok(()) => stored,
            Err(e) => {
                eprintln!("collector round: {source} not stored: {e}");
                false
            }
        });
        let finished = self
            .blocking(move |s| {
                s.store.average_and_clean_up(s.clock.now())?;
                if stored {
                    *s.last_round.lock().unwrap() = Some(s.clock.now());
                }
                Ok(())
            })
            .await;
        if let Err(e) = finished {
            eprintln!("collector round: history job failed: {e}");
        }
    }

    /// Read the Machine and its Storage space (blocking file reads and statfs, so on the blocking pool) and store
    /// them as one round. What fills `/` is not measured here but taken from the last slow measurement.
    async fn collect_machine(&self, at: Timestamp) -> Result<(), String> {
        let shared = self.shared.clone();
        let read = async move {
            tokio::task::spawn_blocking(move || {
                Ok((
                    shared.sources.machine.read(),
                    shared.sources.storage.space(),
                ))
            })
            .await
            .unwrap_or_else(|e| Err(SourceError(format!("reading panicked: {e}"))))
        };
        let (reading, space) = match within_timeout(read).await {
            Ok(both) => both,
            Err(e) => (Err(e.clone()), Err(e)),
        };
        let breakdown = self.shared.latest_breakdown.lock().unwrap().clone();
        self.blocking(move |s| s.store_machine(at, reading, space, breakdown))
            .await
    }

    /// Read the host's SMART export (a blocking file read, so on the blocking pool) and store it.
    async fn collect_smart(&self, at: Timestamp) -> Result<(), String> {
        let shared = self.shared.clone();
        let read = async move {
            tokio::task::spawn_blocking(move || shared.sources.smart.read())
                .await
                .unwrap_or_else(|e| Err(SourceError(format!("reading panicked: {e}"))))
        };
        let reading = within_timeout(read).await;
        self.blocking(move |s| s.store_smart(at, reading)).await
    }

    /// Ask libvirt for the VMs (it runs `virsh`, which blocks, so on the blocking pool) and store them.
    async fn collect_libvirt(&self, at: Timestamp) -> Result<(), String> {
        let shared = self.shared.clone();
        let read = async move {
            tokio::task::spawn_blocking(move || shared.sources.libvirt.read())
                .await
                .unwrap_or_else(|e| Err(SourceError(format!("reading panicked: {e}"))))
        };
        let reading = within_timeout(read).await;
        self.blocking(move |s| s.store_libvirt(at, reading)).await
    }

    /// Ask the Kubernetes API for the Apps and store them.
    async fn collect_kubernetes(&self, at: Timestamp) -> Result<(), String> {
        let reading = within_timeout(self.shared.sources.kubernetes.read()).await;
        self.blocking(move |s| s.store_kubernetes(at, reading))
            .await
    }

    /// Run store work on the blocking pool, as SQLite blocks.
    async fn blocking(
        &self,
        work: impl FnOnce(&Shared) -> Result<(), StoreError> + Send + 'static,
    ) -> Result<(), String> {
        let shared = self.shared.clone();
        match tokio::task::spawn_blocking(move || work(&shared)).await {
            Ok(result) => result.map_err(|e| e.to_string()),
            Err(e) => Err(format!("panicked: {e}")),
        }
    }

    /// Run a collector round every [`COLLECT_EVERY`], forever. A slow round delays the next instead of piling up.
    pub async fn run_collector(self) {
        let mut ticks = tokio::time::interval(COLLECT_EVERY);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            self.collect_once().await;
        }
    }

    /// Run the slow measurements once: measure what fills `/`, for the next rounds to record. Runs on a blocking
    /// thread of its own and shares no lock with a round while it measures, so it never delays one.
    pub async fn run_slow_measurements_once(&self) {
        let shared = self.shared.clone();
        let result = tokio::task::spawn_blocking(move || shared.sources.storage.breakdown())
            .await
            .unwrap_or_else(|e| Err(SourceError(format!("measurement panicked: {e}"))));
        if let Err(e) = &result {
            eprintln!("what fills / not measured: {e}");
        }
        let at = self.shared.clock.now();
        *self.shared.latest_breakdown.lock().unwrap() = Some(Measurement { at, result });
    }

    /// Run the slow measurements every [`SLOW_EVERY`], forever, starting now. A measurement that takes longer
    /// delays the next instead of overlapping it.
    pub async fn run_slow_measurements(self) {
        let mut ticks = tokio::time::interval(SLOW_EVERY);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            self.run_slow_measurements_once().await;
        }
    }

    pub fn router(&self) -> Router {
        let router = web::router(self.shared.clone());
        match &self.login {
            Some(login) => login::guard(router, login.clone()),
            None => router,
        }
    }
}

/// How long a Source may take in one round before it counts as failed for that round.
pub const SOURCE_TIMEOUT: Duration = Duration::from_secs(8);

/// A Source's answer, or a failure once [`SOURCE_TIMEOUT`] has passed.
async fn within_timeout<T>(
    read: impl Future<Output = Result<T, SourceError>>,
) -> Result<T, SourceError> {
    tokio::time::timeout(SOURCE_TIMEOUT, read)
        .await
        .unwrap_or_else(|_| {
            Err(SourceError(format!(
                "no answer within {}s",
                SOURCE_TIMEOUT.as_secs()
            )))
        })
}

impl Shared {
    /// Store one round of the Machine: its reading, its Storage space and the last measurement of what fills `/`.
    /// The Machine's card shows its values from one round. When the whole Machine fails, the round records none
    /// (Storage included, which belongs to the Machine), so the card keeps showing its last good round.
    fn store_machine(
        &self,
        at: Timestamp,
        reading: Result<MachineReading, SourceError>,
        space: Result<StorageSpace, SourceError>,
        breakdown: Option<Measurement<RootBreakdown>>,
    ) -> Result<(), StoreError> {
        let mut readings = Vec::new();
        let mut statuses: Vec<(String, Option<String>)> = Vec::new();
        let status = |section| section_source(MACHINE, section);

        let machine_answered = match reading {
            Ok(reading) => {
                readings.extend(series::machine_series(&reading));
                for (section, error) in series::machine_section_errors(&reading) {
                    statuses.push((status(section), error.map(|e| e.0.clone())));
                }
                statuses.push((MACHINE.into(), None));
                true
            }
            Err(e) => {
                statuses.push((MACHINE.into(), Some(e.0)));
                false
            }
        };

        match space {
            Ok(space) => {
                readings.extend(series::storage_series(&space));
                let error = space
                    .unallocated_bytes
                    .err()
                    .map(|e| format!("unallocated disk space: {e}"));
                statuses.push((status(Section::Storage), error));
            }
            Err(e) => statuses.push((status(Section::Storage), Some(e.0))),
        }

        match breakdown {
            Some(measured) if at.duration_since(measured.at) > SLOW_STALE_AFTER => {
                let reason = format!("not measured since {}", measured.at);
                statuses.push((status(Section::StorageBreakdown), Some(reason)));
            }
            Some(Measurement {
                result: Ok(breakdown),
                ..
            }) => {
                readings.extend(series::breakdown_series(&breakdown));
                statuses.push((status(Section::StorageBreakdown), None));
                // Each Volume's used space is its own subject's, whether or not the rest of the Machine answered.
                for folder in &breakdown.volume_folders {
                    self.store.record(
                        &volume_subject(&folder.namespace, &folder.claim),
                        at,
                        &series::volume_series(folder),
                    )?;
                }
                self.store
                    .put_snapshot(VOLUME_FOLDERS_SNAPSHOT, at, &breakdown.volume_folders)?;
            }
            Some(Measurement { result: Err(e), .. }) => {
                statuses.push((status(Section::StorageBreakdown), Some(e.0)));
            }
            // Not measured yet since the start: nothing to show and nothing wrong.
            None => {}
        }

        if machine_answered {
            self.store.record(MACHINE, at, &readings)?;
        }
        for (source, error) in &statuses {
            self.store
                .record_source_status(source, at, error.as_deref())?;
        }
        Ok(())
    }

    /// Store the VMs: each running VM's Usage as Series under its own subject, and the list of VMs with their states
    /// as the VMs' snapshot. When libvirt failed, the last snapshot stays and the VMs show as unavailable.
    fn store_libvirt(
        &self,
        at: Timestamp,
        reading: Result<Vec<sources::Vm>, SourceError>,
    ) -> Result<(), StoreError> {
        match reading {
            Ok(vms) => {
                for vm in &vms {
                    if let Some(usage) = &vm.usage {
                        self.store
                            .record(&vm_subject(&vm.name), at, &series::vm_series(usage))?;
                    }
                }
                let listing: Vec<_> = vms
                    .into_iter()
                    .map(|vm| VmListing {
                        name: vm.name,
                        state: vm.state,
                    })
                    .collect();
                self.store.put_snapshot(VMS_SNAPSHOT, at, &listing)?;
                self.store.record_source_status(LIBVIRT, at, None)
            }
            Err(e) => self.store.record_source_status(LIBVIRT, at, Some(&e.0)),
        }
    }

    /// Store the Apps: each App's CPU and memory as Series, and the whole reading (Statuses and Pods) as the Apps'
    /// snapshot. When the source failed, the last snapshot stays and the Apps show as unavailable.
    fn store_kubernetes(
        &self,
        at: Timestamp,
        reading: Result<KubernetesReading, SourceError>,
    ) -> Result<(), StoreError> {
        match reading {
            Ok(reading) => {
                for app in &reading.apps {
                    self.store
                        .record(&app_subject(&app.name), at, &series::app_series(app))?;
                }
                self.store.put_snapshot(APPS_SNAPSHOT, at, &reading)?;
                self.store.record_source_status(
                    &section_source(KUBERNETES, Section::AppUsage),
                    at,
                    reading.usage_error.as_ref().map(|e| e.0.as_str()),
                )?;
                self.store.record_source_status(KUBERNETES, at, None)
            }
            Err(e) => self.store.record_source_status(KUBERNETES, at, Some(&e.0)),
        }
    }

    /// Store Drive Health: its Series are the Machine's (placed after the Machine source's own, see
    /// [`SMART_POSITIONS_FROM`]), and the self-assessment is kept as a snapshot.
    fn store_smart(
        &self,
        at: Timestamp,
        reading: Result<DriveHealth, SourceError>,
    ) -> Result<(), StoreError> {
        match reading {
            Ok(health) => {
                self.store.record_from_position(
                    MACHINE,
                    at,
                    SMART_POSITIONS_FROM,
                    &series::drive_health_series(&health),
                )?;
                self.store
                    .put_snapshot(SMART, health.read_at, &health.self_assessment)?;
                self.store.record_source_status(SMART, at, None)
            }
            Err(e) => self.store.record_source_status(SMART, at, Some(&e.0)),
        }
    }
}
