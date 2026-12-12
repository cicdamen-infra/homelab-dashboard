//! Homelab dashboard: a read-only status page for the homelab. See `GLOSSARY.md` for the terms used here.

pub mod clock;
pub mod sources;
pub mod store;
mod web;

use std::sync::{Arc, Mutex};

use axum::Router;
use clock::Clock;
use sources::Sources;
use store::Store;

/// How often the collector asks every Source for readings.
pub const COLLECT_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

/// The subject name under which the Machine's readings are stored.
pub(crate) const MACHINE: &str = "machine";

/// The collector, the store and the web server, sharing one state.
#[derive(Clone)]
pub struct App {
    inner: Arc<Inner>,
}

pub(crate) struct Inner {
    pub(crate) sources: Sources,
    pub(crate) store: Store,
    pub(crate) clock: Arc<dyn Clock>,
    /// When the last collector round finished, for the health endpoint. Not persisted: after a restart the app is
    /// unhealthy until its first round.
    pub(crate) last_round: Mutex<Option<jiff::Timestamp>>,
}

impl App {
    pub fn new(sources: Sources, store: Store, clock: Arc<dyn Clock>) -> Self {
        Self {
            inner: Arc::new(Inner {
                sources,
                store,
                clock,
                last_round: Mutex::new(None),
            }),
        }
    }

    /// One collector round: ask every Source for readings and store them.
    pub async fn collect_once(&self) {
        let inner = self.inner.clone();
        tokio::task::spawn_blocking(move || inner.collect())
            .await
            .expect("collector round panicked");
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
        web::router(self.inner.clone())
    }
}

impl Inner {
    fn collect(&self) {
        let at = self.clock.now();
        match self.sources.machine.read() {
            Ok(reading) => {
                self.store.record_source(MACHINE, at, None).unwrap();
                self.store_machine(at, &reading);
            }
            Err(e) => self.store.record_source(MACHINE, at, Some(&e.0)).unwrap(),
        }
        *self.last_round.lock().unwrap() = Some(self.clock.now());
    }

    fn store_machine(&self, at: jiff::Timestamp, reading: &sources::MachineReading) {
        {
            if let Some(cpu) = reading.cpu_percent {
                self.store.record(MACHINE, "cpu_percent", at, cpu).unwrap();
            }
            let mem = reading.memory;
            self.store
                .record(MACHINE, "memory_total_bytes", at, mem.total_bytes as f64)
                .unwrap();
            self.store
                .record(
                    MACHINE,
                    "memory_available_bytes",
                    at,
                    mem.available_bytes as f64,
                )
                .unwrap();
            self.store
                .record(MACHINE, "memory_used_bytes", at, mem.used_bytes() as f64)
                .unwrap();
        }
    }
}
