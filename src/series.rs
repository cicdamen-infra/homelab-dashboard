//! Series: the numbers the dashboard keeps history for. Every Series the collector records is stored, served by the
//! JSON API and drawn as a sparkline on the overview, in its [`Section`], with no further code.
//!
//! To add a Series of the Machine: add a field to the reading of the Source it comes from (and its parsing there),
//! then push one [`SeriesReading`] for it in that Source's function here: [`machine_series`] for the Machine source,
//! [`storage_series`] and [`breakdown_series`] for the Storage source's two readings, [`drive_health_series`] for
//! the SMART source (the SSD's Temperature and Drive Health). Those are the only places a Machine Series is named
//! (its metric), labelled, put in a section and given a unit, and, with [`SeriesReading::with_threshold`], given
//! the [`Threshold`] past which the overview shows it amber or red. A Series that also gets a 7-day chart is listed
//! in [`Section::week_charts`]. A part of the Machine source that can fail on its own (so its section shows
//! "unavailable" while the rest renders) is listed in [`machine_section_errors`]; Storage's sections are recorded
//! by the collector (`Shared::store_machine` in `lib.rs`); a section that comes from a Source of its own names it
//! in [`Section::own_source`].
//!
//! A **Volume**'s used space is a Series of its own, in [`volume_series`], under [`crate::store::volume_subject`].
//!
//! An App's Series are named in [`app_series`], under the subject [`crate::store::app_subject`]; the overview shows
//! every Series an App has on its card.
//!
//! A running **VM**'s Series work the same way, in [`vm_series`], from [`VmUsage`]; they are stored under the VM's
//! own subject ([`crate::vms::vm_subject`]).

use std::fmt::Write;

use serde::Serialize;

use crate::level::Threshold;
use crate::sources::{
    App, DriveHealth, MachineReading, RootBreakdown, SourceError, StorageSpace, VmUsage,
    VolumeFolder,
};
use crate::store::SMART;

/// One reading of a Series: its value at one moment, with how to show it.
#[derive(Clone, Debug, PartialEq)]
pub struct SeriesReading {
    /// The part of its subject's card the Series is shown in.
    pub section: Section,
    /// Stable key of the Series within its subject, such as `cpu_percent`. Used in URLs and in the store, so it must
    /// stay the same across releases; use only `a-z`, `0-9` and `_`.
    pub metric: String,
    /// What the owner reads next to the sparkline, such as "CPU".
    pub label: String,
    pub unit: Unit,
    pub value: f64,
    /// Where the value turns amber and red, if it ever does.
    pub threshold: Option<Threshold>,
}

impl SeriesReading {
    pub fn new(
        section: Section,
        metric: impl Into<String>,
        label: impl Into<String>,
        unit: Unit,
        value: f64,
    ) -> Self {
        Self {
            section,
            metric: metric.into(),
            label: label.into(),
            unit,
            value,
            threshold: None,
        }
    }

    /// The same reading, coloured amber or red past `threshold`.
    pub fn with_threshold(self, threshold: Threshold) -> Self {
        Self {
            threshold: Some(threshold),
            ..self
        }
    }
}

/// What a series' values measure, which decides how they are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    /// 0–100.
    Percent,
    Bytes,
    BytesPerSecond,
    /// A plain number, such as a load average.
    Number,
    /// A length of time, such as uptime.
    Seconds,
    Celsius,
    Watts,
    /// CPU cores, as Kubernetes counts them (1000 millicores to a core).
    Cores,
    /// A length of time in whole hours, such as power-on hours.
    Hours,
    /// A whole number of events, such as an error counter.
    Count,
}

impl Unit {
    const ALL: [Unit; 10] = [
        Unit::Percent,
        Unit::Bytes,
        Unit::BytesPerSecond,
        Unit::Number,
        Unit::Seconds,
        Unit::Celsius,
        Unit::Watts,
        Unit::Cores,
        Unit::Hours,
        Unit::Count,
    ];

    /// The unit's key in the store, the same as its name in the JSON API.
    pub(crate) fn key(self) -> &'static str {
        match self {
            Unit::Percent => "percent",
            Unit::Bytes => "bytes",
            Unit::BytesPerSecond => "bytes_per_second",
            Unit::Number => "number",
            Unit::Seconds => "seconds",
            Unit::Celsius => "celsius",
            Unit::Watts => "watts",
            Unit::Cores => "cores",
            Unit::Hours => "hours",
            Unit::Count => "count",
        }
    }

    pub(crate) fn from_key(key: &str) -> Option<Self> {
        Unit::ALL.into_iter().find(|u| u.key() == key)
    }

    /// A value as the owner reads it, such as `37.5%`, `4.0 GiB` (or `48.5 MiB` below half a GiB), `1.5 MiB/s`,
    /// `3d 4h 5m`, `52.0 °C`, `6.3 W`, `25 millicores` (or `1.25 cores` from one core up), `15468 h` or `0`.
    pub fn format(self, value: f64) -> String {
        const MIB: f64 = 1024.0 * 1024.0;
        const GIB: f64 = 1024.0 * MIB;
        match self {
            Unit::Percent => format!("{value:.1}%"),
            Unit::Bytes if value.abs() < GIB / 2.0 => format!("{:.1} MiB", value / MIB),
            Unit::Bytes => format!("{:.1} GiB", value / GIB),
            Unit::Cores if value.abs() < 1.0 => format!("{:.0} millicores", value * 1000.0),
            Unit::Cores => format!("{value:.2} cores"),
            Unit::BytesPerSecond => format_rate(value),
            Unit::Number => format!("{value:.2}"),
            Unit::Seconds => format_duration(value),
            Unit::Celsius => format!("{value:.1} °C"),
            Unit::Watts => format!("{value:.1} W"),
            Unit::Hours => format!("{value:.0} h"),
            Unit::Count => format!("{value:.0}"),
        }
    }
}

/// Bytes per second in the largest binary unit that keeps the number at 1 or more.
fn format_rate(bytes_per_second: f64) -> String {
    const STEPS: [&str; 4] = ["KiB/s", "MiB/s", "GiB/s", "TiB/s"];
    if bytes_per_second.abs() < 1024.0 {
        return format!("{bytes_per_second:.0} B/s");
    }
    let mut value = bytes_per_second / 1024.0;
    let mut unit = STEPS[0];
    for next in &STEPS[1..] {
        if value.abs() < 1024.0 {
            break;
        }
        value /= 1024.0;
        unit = next;
    }
    format!("{value:.1} {unit}")
}

/// Whole seconds as days, hours and minutes (`3d 4h 5m`), or as seconds under a minute.
fn format_duration(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    if total < 60 {
        return format!("{total}s");
    }
    let (days, hours, minutes) = (total / 86_400, total % 86_400 / 3_600, total % 3_600 / 60);
    let mut out = String::new();
    if days > 0 {
        write!(out, "{days}d ").unwrap();
    }
    if days > 0 || hours > 0 {
        write!(out, "{hours}h ").unwrap();
    }
    write!(out, "{minutes}m").unwrap();
    out
}

/// The part of a subject's card a Series is shown in. The overview shows sections in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Cpu,
    MemoryAndSwap,
    Network,
    Disk,
    Temperature,
    PowerEstimate,
    /// Filesystem space and unallocated disk space, from the Storage source each round.
    Storage,
    /// What fills `/`, from the Storage source's slow measurement.
    StorageBreakdown,
    /// The SSD's Drive Health, from the SMART source.
    DriveHealth,
    /// An App's CPU and memory.
    AppUsage,
    /// Series recorded before sections existed, until their next round puts them in their own.
    Other,
}

impl Section {
    /// Every section, in the order the overview shows them.
    pub const ALL: [Section; 11] = [
        Section::Cpu,
        Section::MemoryAndSwap,
        Section::Network,
        Section::Disk,
        Section::Temperature,
        Section::PowerEstimate,
        Section::Storage,
        Section::StorageBreakdown,
        Section::DriveHealth,
        Section::AppUsage,
        Section::Other,
    ];

    /// The section's key in the store. Also names the section's own status: see [`crate::store::section_source`].
    pub(crate) fn key(self) -> &'static str {
        match self {
            Section::Cpu => "cpu",
            Section::MemoryAndSwap => "memory",
            Section::Network => "network",
            Section::Disk => "disk",
            Section::Temperature => "temperature",
            Section::PowerEstimate => "power_estimate",
            Section::Storage => "storage",
            Section::StorageBreakdown => "storage_breakdown",
            Section::DriveHealth => "drive_health",
            Section::AppUsage => "app_usage",
            Section::Other => "other",
        }
    }

    pub(crate) fn from_key(key: &str) -> Option<Self> {
        Section::ALL.into_iter().find(|s| s.key() == key)
    }

    /// The Source whose status is this section's, when the section has a Source of its own rather than being part of
    /// its subject's: Drive Health comes from SMART, which fails or answers apart from the rest of the Machine.
    pub fn own_source(self) -> Option<&'static str> {
        match self {
            Section::DriveHealth => Some(SMART),
            _ => None,
        }
    }

    /// What the owner must know to read the section right, shown under its heading.
    pub fn note(self) -> Option<&'static str> {
        match self {
            Section::PowerEstimate => {
                Some("Estimate of the CPU package from its own RAPL counters, not wall power.")
            }
            Section::StorageBreakdown => Some(
                "Measured about every hour by walking the folders, so it can lag behind the filesystem figures.",
            ),
            _ => None,
        }
    }

    /// The Series of the Machine the section also charts over 7 days, below its sparklines, with each chart's
    /// caption.
    pub fn week_charts(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Section::Storage => &[(FS_ROOT_USED_PERCENT, "/ full, 7 days")],
            _ => &[],
        }
    }

    /// The section's heading.
    pub fn title(self) -> &'static str {
        match self {
            Section::Cpu => "CPU",
            Section::MemoryAndSwap => "Memory and swap",
            Section::Network => "Network",
            Section::Disk => "Disk I/O",
            Section::Temperature => "Temperature",
            Section::PowerEstimate => "Power Estimate",
            Section::Storage => "Storage",
            Section::StorageBreakdown => "What fills /",
            Section::AppUsage => "App CPU and memory",
            Section::DriveHealth => "Drive Health",
            Section::Other => "Other",
        }
    }
}

/// Turn a name from the outside world, such as a network interface or a sensor label, into a part of a metric key:
/// ASCII letters are lowercased, digits kept, and anything else becomes `_`. (`enp1s0.42-Lan` becomes
/// `enp1s0_42_lan`.)
pub fn metric_key_part(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            'a'..='z' | '0'..='9' => c,
            'A'..='Z' => c.to_ascii_lowercase(),
            _ => '_',
        })
        .collect()
}

/// Machine series the overview also shows as plain values, beside their sparklines.
pub const CPU_PERCENT: &str = "cpu_percent";
pub const MEMORY_USED_BYTES: &str = "memory_used_bytes";
pub const MEMORY_TOTAL_BYTES: &str = "memory_total_bytes";

/// How much of the memory is in use, as a share of the total: of the Machine (coloured by [`Threshold::Memory`]) or of
/// a VM. Shown as a meter, and on the overview's Headline for the Machine.
pub const MEMORY_USED_PERCENT: &str = "memory_used_percent";

/// How full the root filesystem is, which the overview also charts over 7 days and shows on its Headline.
pub const FS_ROOT_USED_PERCENT: &str = "fs_root_used_percent";
/// The root filesystem's size and free space, against which the overview draws what fills `/`.
pub const FS_ROOT_TOTAL_BYTES: &str = "fs_root_total_bytes";
pub const FS_ROOT_FREE_BYTES: &str = "fs_root_free_bytes";

/// The CPU package's Temperature, on the overview's Headline.
pub const CPU_TEMPERATURE_PACKAGE: &str = "cpu_temperature_package_celsius";

/// The SSD's remaining life, on the overview's Headline.
pub const SSD_REMAINING_LIFE: &str = "ssd_remaining_life_percent";

/// Every Series in one reading of the Machine, in the order the overview shows them within their sections. A value
/// the reading lacks (CPU on the very first read, a failed Temperature or Power Estimate) is left out.
pub fn machine_series(reading: &MachineReading) -> Vec<SeriesReading> {
    let mut series = Vec::new();
    // Sections show their Series in this order, so the share of memory in use comes first in its own, wherever it is
    // pushed. It is pushed here, before `push` borrows `series`, as it has a threshold.
    let memory = &reading.memory;
    if memory.total_bytes > 0 {
        series.push(
            SeriesReading::new(
                Section::MemoryAndSwap,
                MEMORY_USED_PERCENT,
                "Memory in use",
                Unit::Percent,
                memory.used_bytes() as f64 / memory.total_bytes as f64 * 100.0,
            )
            .with_threshold(Threshold::Memory),
        );
    }
    let mut push = |section, metric: String, label: String, unit, value| {
        series.push(SeriesReading::new(section, metric, label, unit, value));
    };
    let cpu_temperature = |metric: String, label: &str, celsius| {
        SeriesReading::new(Section::Temperature, metric, label, Unit::Celsius, celsius)
            .with_threshold(Threshold::CpuTemperature)
    };

    let usage = &reading.usage;

    if let Some(cpu) = reading.cpu_percent {
        push(
            Section::Cpu,
            CPU_PERCENT.into(),
            "CPU".into(),
            Unit::Percent,
            cpu,
        );
    }
    for (core, percent) in usage.per_core_cpu_percent.iter().flatten().enumerate() {
        push(
            Section::Cpu,
            format!("cpu{core}_percent"),
            format!("Core {core}"),
            Unit::Percent,
            *percent,
        );
    }
    if let Some(load) = usage.load_average {
        for (minutes, value) in [(1, load.one), (5, load.five), (15, load.fifteen)] {
            push(
                Section::Cpu,
                format!("load_average_{minutes}m"),
                format!("Load average {minutes} min"),
                Unit::Number,
                value,
            );
        }
    }
    if let Some(uptime) = usage.uptime {
        push(
            Section::Cpu,
            "uptime_seconds".into(),
            "Uptime".into(),
            Unit::Seconds,
            uptime.as_secs_f64(),
        );
    }

    push(
        Section::MemoryAndSwap,
        MEMORY_USED_BYTES.into(),
        "Memory used".into(),
        Unit::Bytes,
        memory.used_bytes() as f64,
    );
    push(
        Section::MemoryAndSwap,
        MEMORY_TOTAL_BYTES.into(),
        "Memory total".into(),
        Unit::Bytes,
        memory.total_bytes as f64,
    );
    if let Some(swap) = usage.swap {
        if swap.total_bytes > 0 {
            push(
                Section::MemoryAndSwap,
                "swap_used_percent".into(),
                "Swap in use".into(),
                Unit::Percent,
                swap.used_bytes as f64 / swap.total_bytes as f64 * 100.0,
            );
        }
        push(
            Section::MemoryAndSwap,
            "swap_used_bytes".into(),
            "Swap used".into(),
            Unit::Bytes,
            swap.used_bytes as f64,
        );
        push(
            Section::MemoryAndSwap,
            "swap_total_bytes".into(),
            "Swap total".into(),
            Unit::Bytes,
            swap.total_bytes as f64,
        );
    }

    for interface in &usage.network {
        let Some(throughput) = interface.throughput else {
            continue;
        };
        let key = metric_key_part(&interface.name);
        for (direction, value) in [
            ("in", throughput.in_bytes_per_second),
            ("out", throughput.out_bytes_per_second),
        ] {
            push(
                Section::Network,
                format!("net_{key}_{direction}_bytes_per_second"),
                format!("{} {direction}", interface.name),
                Unit::BytesPerSecond,
                value,
            );
        }
    }

    if let Some(disk) = usage.disk_io {
        for (direction, value) in [
            ("read", disk.read_bytes_per_second),
            ("write", disk.write_bytes_per_second),
        ] {
            push(
                Section::Disk,
                format!("disk_sda_{direction}_bytes_per_second"),
                format!("sda {direction}"),
                Unit::BytesPerSecond,
                value,
            );
        }
    }

    if let Ok(power) = &reading.power {
        for (part, watts) in [
            ("package", power.package_watts),
            ("core", power.core_watts),
            ("uncore", power.uncore_watts),
        ] {
            if let Some(watts) = watts {
                push(
                    Section::PowerEstimate,
                    format!("power_{part}_watts"),
                    capitalise(part),
                    Unit::Watts,
                    watts,
                );
            }
        }
    }

    if let Ok(temperature) = &reading.temperature {
        series.push(cpu_temperature(
            CPU_TEMPERATURE_PACKAGE.into(),
            "CPU package",
            temperature.package_celsius,
        ));
        for core in &temperature.cores {
            series.push(cpu_temperature(
                format!("cpu_temperature_{}_celsius", metric_key_part(&core.label)),
                &core.label,
                core.celsius,
            ));
        }
    }
    series
}

/// Every Series in one reading of a running VM's Usage, in the order the overview shows them. A value the reading
/// lacks (CPU and throughput on the first read) is left out. Stored under the VM's own subject
/// ([`crate::vms::vm_subject`]).
pub fn vm_series(usage: &VmUsage) -> Vec<SeriesReading> {
    let bytes = |b: Option<u64>| b.map(|b| b as f64);
    let disk = usage.disk;
    let network = usage.network;
    let memory_percent = match (usage.memory_used_bytes, usage.memory_total_bytes) {
        (Some(used), Some(total)) if total > 0 => Some(used as f64 / total as f64 * 100.0),
        _ => None,
    };
    [
        (
            Section::Cpu,
            CPU_PERCENT,
            "CPU",
            Unit::Percent,
            usage.cpu_percent,
        ),
        (
            Section::MemoryAndSwap,
            MEMORY_USED_PERCENT,
            "Memory in use",
            Unit::Percent,
            memory_percent,
        ),
        (
            Section::MemoryAndSwap,
            MEMORY_USED_BYTES,
            "Memory used",
            Unit::Bytes,
            bytes(usage.memory_used_bytes),
        ),
        (
            Section::MemoryAndSwap,
            MEMORY_TOTAL_BYTES,
            "Memory total",
            Unit::Bytes,
            bytes(usage.memory_total_bytes),
        ),
        (
            Section::Disk,
            "disk_read_bytes_per_second",
            "Disk read",
            Unit::BytesPerSecond,
            disk.map(|d| d.read_bytes_per_second),
        ),
        (
            Section::Disk,
            "disk_write_bytes_per_second",
            "Disk write",
            Unit::BytesPerSecond,
            disk.map(|d| d.write_bytes_per_second),
        ),
        (
            Section::Network,
            "net_in_bytes_per_second",
            "Network in",
            Unit::BytesPerSecond,
            network.map(|n| n.in_bytes_per_second),
        ),
        (
            Section::Network,
            "net_out_bytes_per_second",
            "Network out",
            Unit::BytesPerSecond,
            network.map(|n| n.out_bytes_per_second),
        ),
    ]
    .into_iter()
    .filter_map(|(section, metric, label, unit, value)| {
        Some(SeriesReading::new(section, metric, label, unit, value?))
    })
    .collect()
}

/// The parts of the Machine that fail on their own while the rest of the reading succeeds, with why each failed
/// this round (`None` when it was read). The collector records these as the sections' statuses.
pub fn machine_section_errors(reading: &MachineReading) -> [(Section, Option<&SourceError>); 2] {
    [
        (Section::Temperature, reading.temperature.as_ref().err()),
        (Section::PowerEstimate, reading.power.as_ref().err()),
    ]
}

/// Every Series in one reading of the Machine's Storage space: per filesystem how full it is (coloured by
/// [`Threshold::Filesystem`]), used, free and total; then the unallocated disk space, unless that failed.
pub fn storage_series(space: &StorageSpace) -> Vec<SeriesReading> {
    let mut series = Vec::new();
    for fs in &space.filesystems {
        // `/` is `root`, `/boot/efi` is `boot_efi`.
        let key = match fs.mount.trim_matches('/') {
            "" => "root".to_string(),
            path => metric_key_part(path),
        };
        let label = |what: &str| format!("{} {what}", fs.mount);
        series.push(
            SeriesReading::new(
                Section::Storage,
                format!("fs_{key}_used_percent"),
                label("full"),
                Unit::Percent,
                fs.used_percent(),
            )
            .with_threshold(Threshold::Filesystem),
        );
        for (what, bytes) in [
            ("used", fs.used_bytes),
            ("free", fs.free_bytes),
            ("total", fs.total_bytes),
        ] {
            series.push(SeriesReading::new(
                Section::Storage,
                format!("fs_{key}_{what}_bytes"),
                label(what),
                Unit::Bytes,
                bytes as f64,
            ));
        }
    }
    if let Ok(bytes) = space.unallocated_bytes {
        series.push(SeriesReading::new(
            Section::Storage,
            "disk_unallocated_bytes",
            "Unallocated disk space",
            Unit::Bytes,
            bytes as f64,
        ));
    }
    series
}

/// The SSD's Temperature: a Machine Series in the Temperature section, but from the SMART source.
pub const SSD_TEMPERATURE: &str = "ssd_temperature_celsius";

/// The Source a Series comes from, when that is not its section's: the SSD's Temperature sits with the CPU's but
/// comes from SMART, so it shows "unavailable" on its own when SMART fails.
pub fn series_own_source(metric: &str) -> Option<&'static str> {
    (metric == SSD_TEMPERATURE).then_some(SMART)
}

/// Every Series in one reading of the SSD's SMART data, in the order the overview shows them: its Temperature (in
/// the Temperature section), then its Drive Health. A value the drive doesn't report is left out. The
/// self-assessment is not a number, so it is not a Series; the collector keeps it as a snapshot.
pub fn drive_health_series(health: &DriveHealth) -> Vec<SeriesReading> {
    let mut series = Vec::new();
    if let Some(celsius) = health.temperature_celsius {
        series.push(SeriesReading::new(
            Section::Temperature,
            SSD_TEMPERATURE,
            "SSD",
            Unit::Celsius,
            celsius,
        ));
    }
    if let Some(hours) = health.power_on_hours {
        series.push(SeriesReading::new(
            Section::DriveHealth,
            "ssd_power_on_hours",
            "Power-on hours",
            Unit::Hours,
            hours,
        ));
    }
    if let Some(percent) = health.remaining_life_percent {
        series.push(
            SeriesReading::new(
                Section::DriveHealth,
                SSD_REMAINING_LIFE,
                "Remaining life (vendor attribute, unverified)",
                Unit::Percent,
                percent,
            )
            .with_threshold(Threshold::RemainingLife),
        );
    }
    for counter in &health.error_counters {
        series.push(
            SeriesReading::new(
                Section::DriveHealth,
                format!("ssd_error_counter_{}", counter.attribute),
                counter.label(),
                Unit::Count,
                counter.count as f64,
            )
            .with_threshold(Threshold::ErrorCounter),
        );
    }
    series
}

/// Every Series in one measurement of what fills `/`.
pub fn breakdown_series(breakdown: &RootBreakdown) -> Vec<SeriesReading> {
    [
        ("images", "Container images", breakdown.images_bytes),
        ("volumes", "Volumes", breakdown.volumes_bytes),
        ("logs", "Logs", breakdown.logs_bytes),
        ("other", "Other", breakdown.other_bytes),
    ]
    .into_iter()
    .map(|(part, label, bytes)| {
        SeriesReading::new(
            Section::StorageBreakdown,
            format!("root_{part}_bytes"),
            label,
            Unit::Bytes,
            bytes as f64,
        )
    })
    .collect()
}

fn capitalise(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or(String::new(), |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// A Volume's Series, from its local-path folder in the slow measurement: its used space, stored under
/// [`crate::store::volume_subject`].
pub fn volume_series(folder: &VolumeFolder) -> Vec<SeriesReading> {
    vec![SeriesReading::new(
        Section::StorageBreakdown,
        VOLUME_USED_BYTES,
        "Used",
        Unit::Bytes,
        folder.used_bytes as f64,
    )]
}

/// The metric of a Volume's used space.
pub const VOLUME_USED_BYTES: &str = "used_bytes";

/// An App's Series, under its own subject ([`crate::store::app_subject`]): CPU and memory summed over its Pods. Left
/// out when metrics-server could not be read.
pub fn app_series(app: &App) -> Vec<SeriesReading> {
    let mut series = Vec::new();
    if let Some(cores) = app.cpu_cores {
        series.push(SeriesReading::new(
            Section::AppUsage,
            "cpu_cores",
            "CPU",
            Unit::Cores,
            cores,
        ));
    }
    if let Some(bytes) = app.memory_bytes {
        series.push(SeriesReading::new(
            Section::AppUsage,
            "memory_bytes",
            "Memory",
            Unit::Bytes,
            bytes,
        ));
    }
    series
}
