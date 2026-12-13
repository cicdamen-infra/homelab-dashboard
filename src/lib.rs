//! Homelab dashboard: a read-only status page for the homelab. See `GLOSSARY.md` for the terms used here.

pub mod clock;
pub mod level;
pub mod series;
pub mod sources;
pub mod store;
mod web;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use clock::Clock;
use jiff::Timestamp;
use series::Section;
use sources::{KubernetesReading, MachineReading, SourceError, Sources};
use store::{APPS_SNAPSHOT, KUBERNETES, MACHINE, Store, StoreError, app_subject, section_source};

/// How often the collector asks every Source for readings.
pub const COLLECT_EVERY: Duration = Duration::from_secs(10);

/// The dashboard: the collector, the store and the web server, sharing one state. (Not an **App**: in the glossary
/// that is an Argo CD Application the dashboard shows.)
#[derive(Clone)]
pub struct Dashboard {
    shared: Arc<Shared>,
}

/// What the collector and the web server share.
pub(crate) struct Shared {
    pub(crate) sources: Sources,
    pub(crate) store: Store,
    pub(crate) clock: Arc<dyn Clock>,
    /// When the last collector round finished, for the health endpoint. Not persisted: after a restart the dashboard
    /// is unhealthy until its first round.
    pub(crate) last_round: Mutex<Option<Timestamp>>,
}

impl Dashboard {
    pub fn new(sources: Sources, store: Store, clock: Arc<dyn Clock>) -> Self {
        Self {
            shared: Arc::new(Shared {
                sources,
                store,
                clock,
                last_round: Mutex::new(None),
            }),
        }
    }

    /// One collector round: ask every Source for readings, all at once, and store each Source's as soon as it
    /// answers; then run the history job (averaging and cleanup), so history follows the clock without a timer of
    /// its own. A Source that takes longer than [`SOURCE_TIMEOUT`] is recorded as unavailable for the round (its
    /// late answer is dropped), so a hung one can't hold up the others or the next round. A round whose readings can't be stored is reported; it doesn't
    /// count as finished, so the health endpoint notices if that keeps happening.
    pub async fn collect_once(&self) {
        let at = self.shared.clock.now();
        let (machine, kubernetes) =
            tokio::join!(self.collect_machine(at), self.collect_kubernetes(at),);
        let stored = [("Machine", machine), ("Kubernetes", kubernetes)]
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

    /// Read the Machine (blocking file reads, so on the blocking pool) and store its reading.
    async fn collect_machine(&self, at: Timestamp) -> Result<(), String> {
        let shared = self.shared.clone();
        let read = async move {
            tokio::task::spawn_blocking(move || shared.sources.machine.read())
                .await
                .unwrap_or_else(|e| Err(SourceError(format!("reading panicked: {e}"))))
        };
        let reading = within_timeout(read).await;
        self.blocking(move |s| s.store_machine(at, reading)).await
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

    pub fn router(&self) -> Router {
        web::router(self.shared.clone())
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
    fn store_machine(
        &self,
        at: Timestamp,
        reading: Result<MachineReading, SourceError>,
    ) -> Result<(), StoreError> {
        match reading {
            Ok(reading) => {
                self.store
                    .record(MACHINE, at, &series::machine_series(&reading))?;
                for (section, error) in series::machine_section_errors(&reading) {
                    self.store.record_source_status(
                        &section_source(MACHINE, section),
                        at,
                        error.map(|e| e.0.as_str()),
                    )?;
                }
                self.store.record_source_status(MACHINE, at, None)
            }
            Err(e) => self.store.record_source_status(MACHINE, at, Some(&e.0)),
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
}
