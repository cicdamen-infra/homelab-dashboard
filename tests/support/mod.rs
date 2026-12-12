//! Seam 1 harness: the whole app in-process, with fake Sources, an in-memory store and a manual clock.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use homelab_dashboard::Dashboard;
use homelab_dashboard::clock::ManualClock;
use homelab_dashboard::sources::{MachineReading, MachineSource, Memory, SourceError, Sources};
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
        usage: Default::default(),
        temperature: Err(SourceError("not faked".into())),
        power: Err(SourceError("not faked".into())),
    }
}

pub struct Harness {
    pub app: Dashboard,
    pub clock: Arc<ManualClock>,
    pub machine: Arc<FakeMachine>,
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
    let app = Dashboard::new(
        Sources {
            machine: machine.clone(),
        },
        Store::in_memory().unwrap(),
        clock.clone(),
    );
    Harness {
        app,
        clock,
        machine,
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
