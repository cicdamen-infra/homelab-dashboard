//! Sources: the app's only boundary to the outside world. Each one turns an external system into typed readings.

mod kubernetes;
mod machine;

use std::fmt;
use std::sync::Arc;

pub use kubernetes::{
    App, Application, ApplicationStatus, ClusterObjects, ContainerMetrics, KubeSource,
    KubernetesReading, KubernetesSource, Owner, Pod, PodMetrics, ReadFuture, ResourceRef,
    StatusField, apps_from_cluster_objects, parse_quantity,
};
pub use machine::{
    CoreTemperature, CpuTemperature, DiskThroughput, LoadAverage, NetworkInterface,
    NetworkThroughput, PowerEstimate, ProcMachineSource, Swap, UsageDetail,
};

/// Why a Source could not produce a reading this round.
#[derive(Clone, Debug, PartialEq)]
pub struct SourceError(pub String);

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SourceError {}

/// Memory of the Machine, in bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Memory {
    pub total_bytes: u64,
    pub available_bytes: u64,
}

impl Memory {
    pub fn used_bytes(&self) -> u64 {
        self.total_bytes.saturating_sub(self.available_bytes)
    }
}

/// One reading of the Machine's Usage.
#[derive(Clone, Debug, PartialEq)]
pub struct MachineReading {
    /// CPU busy %, across all cores. `None` on the first read, which has nothing to compare with.
    pub cpu_percent: Option<f64>,
    pub memory: Memory,
    /// Everything else about the Machine's Usage: per-core CPU, load average, swap, uptime, network and disk I/O.
    pub usage: UsageDetail,
    /// CPU Temperature from the `coretemp` sensor. Fails on its own, without failing the rest of the reading.
    pub temperature: Result<CpuTemperature, SourceError>,
    /// The CPU package's Power Estimate from RAPL. Fails on its own (for example when not running as root).
    pub power: Result<PowerEstimate, SourceError>,
}

/// Reads the Machine: `/proc` and `/sys` of the host.
pub trait MachineSource: Send + Sync {
    fn read(&self) -> Result<MachineReading, SourceError>;
}

/// Every Source the collector asks each round.
#[derive(Clone)]
pub struct Sources {
    pub machine: Arc<dyn MachineSource>,
    pub kubernetes: Arc<dyn KubernetesSource>,
}
