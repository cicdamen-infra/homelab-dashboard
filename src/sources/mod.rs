//! Sources: the app's only boundary to the outside world. Each one turns an external system into typed readings.

mod kubernetes;
mod libvirt;
mod machine;
mod smart;

use std::fmt;
use std::sync::Arc;

pub use kubernetes::{
    App, Application, ApplicationStatus, ClusterObjects, ContainerMetrics, KubeSource,
    KubernetesReading, KubernetesSource, Owner, Pod, PodMetrics, ReadFuture, ResourceRef,
    StatusField, Volume, apps_from_cluster_objects, parse_quantity,
};
pub use libvirt::{
    DEFAULT_SOCKET as DEFAULT_LIBVIRT_SOCKET, LibvirtSource, VirshLibvirtSource, Vm, VmState,
    VmUsage,
};
pub use machine::{
    CoreTemperature, CpuTemperature, DiskThroughput, FilesystemSpace, HostStorageSource,
    LoadAverage, NetworkInterface, NetworkThroughput, PowerEstimate, ProcMachineSource, RawSpace,
    RootBreakdown, SpaceReader, Statfs, StorageSpace, Swap, UsageDetail, VolumeFolder,
};
pub use smart::{
    DriveHealth, ERROR_COUNTERS, ErrorCounter, SMART_STALE_AFTER, SelfAssessment, SmartFileSource,
    SmartSource,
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

/// Reads the Machine's Storage, from host folders mounted under the host root (ADR-0002). Part of the Machine, but a Source of its own because its two
/// readings have different costs: [`StorageSource::space`] is read every round, [`StorageSource::breakdown`] on a
/// slow cadence of its own, so a long folder walk never delays a round.
pub trait StorageSource: Send + Sync {
    /// Used, free and total space of the filesystems, and unallocated disk space. Cheap.
    fn space(&self) -> Result<StorageSpace, SourceError>;
    /// What fills `/`. Expensive: walks large folders.
    fn breakdown(&self) -> Result<RootBreakdown, SourceError>;
}

/// Every Source the collector asks.
#[derive(Clone)]
pub struct Sources {
    pub machine: Arc<dyn MachineSource>,
    pub kubernetes: Arc<dyn KubernetesSource>,
    pub storage: Arc<dyn StorageSource>,
    pub smart: Arc<dyn SmartSource>,
    pub libvirt: Arc<dyn LibvirtSource>,
}
