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
use sources::Sources;
use store::{MACHINE, Store, StoreError, section_source};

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

    /// One collector round: ask every Source for readings and store them, then run the history job (averaging and
    /// cleanup), so history follows the clock without a timer of its own. A round whose readings can't be stored is
    /// reported and skipped; it doesn't count as finished, so the health endpoint notices if that keeps happening.
    pub async fn collect_once(&self) {
        let shared = self.shared.clone();
        match tokio::task::spawn_blocking(move || shared.collect()).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => eprintln!("collector round not stored: {e}"),
            Err(e) => eprintln!("collector round panicked: {e}"),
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

impl Shared {
    fn collect(&self) -> Result<(), StoreError> {
        let at = self.clock.now();
        match self.sources.machine.read() {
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
                self.store.record_source_status(MACHINE, at, None)?;
            }
            Err(e) => self.store.record_source_status(MACHINE, at, Some(&e.0))?,
        }
        self.store.average_and_clean_up(self.clock.now())?;
        *self.last_round.lock().unwrap() = Some(self.clock.now());
        Ok(())
    }
}
