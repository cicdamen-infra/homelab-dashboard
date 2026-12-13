//! Series: the numbers the dashboard keeps history for. Every Series the collector records is stored, served by the
//! JSON API and drawn as a sparkline on the overview, in its [`Section`], with no further code.
//!
//! To add a Series of the Machine: add a field to [`MachineReading`] (and its parsing in the Machine source), then
//! push one [`SeriesReading`] for it in [`machine_series`]. That is the only place a Machine Series is named
//! (its metric), labelled, put in a section and given a unit, and, with [`SeriesReading::with_threshold`], given the
//! [`Threshold`] past which the overview shows it amber or red. A part of the Machine that can fail on its own (so its
//! section shows "unavailable" while the rest renders) is listed in [`machine_section_errors`].
//!
//! An App's Series are named in [`app_series`], under the subject [`crate::store::app_subject`]; the overview shows
//! every Series an App has on its card.

use std::fmt::Write;

use serde::Serialize;

use crate::level::Threshold;
use crate::sources::{App, MachineReading, SourceError};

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
}

impl Unit {
    const ALL: [Unit; 8] = [
        Unit::Percent,
        Unit::Bytes,
        Unit::BytesPerSecond,
        Unit::Number,
        Unit::Seconds,
        Unit::Celsius,
        Unit::Watts,
        Unit::Cores,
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
        }
    }

    pub(crate) fn from_key(key: &str) -> Option<Self> {
        Unit::ALL.into_iter().find(|u| u.key() == key)
    }

    /// A value as the owner reads it, such as `37.5%`, `4.0 GiB` (or `48.5 MiB` below half a GiB), `1.5 MiB/s`,
    /// `3d 4h 5m`, `52.0 °C`, `6.3 W` or `25 millicores` (or `1.25 cores` from one core up).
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
    /// An App's CPU and memory.
    AppUsage,
    /// Series recorded before sections existed, until their next round puts them in their own.
    Other,
}

impl Section {
    /// Every section, in the order the overview shows them.
    pub const ALL: [Section; 8] = [
        Section::Cpu,
        Section::MemoryAndSwap,
        Section::Network,
        Section::Disk,
        Section::Temperature,
        Section::PowerEstimate,
        Section::AppUsage,
        Section::Other,
    ];

    /// The section's key in the store. Also names the section's own status: see [`Section::status_source`].
    pub(crate) fn key(self) -> &'static str {
        match self {
            Section::Cpu => "cpu",
            Section::MemoryAndSwap => "memory",
            Section::Network => "network",
            Section::Disk => "disk",
            Section::Temperature => "temperature",
            Section::PowerEstimate => "power_estimate",
            Section::AppUsage => "app_usage",
            Section::Other => "other",
        }
    }

    pub(crate) fn from_key(key: &str) -> Option<Self> {
        Section::ALL.into_iter().find(|s| s.key() == key)
    }

    /// What the owner must know to read the section right, shown under its heading.
    pub fn note(self) -> Option<&'static str> {
        match self {
            Section::PowerEstimate => {
                Some("Estimate of the CPU package from its own RAPL counters, not wall power.")
            }
            _ => None,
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
            Section::AppUsage => "App CPU and memory",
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

/// Every Series in one reading of the Machine, in the order the overview shows them within their sections. A value
/// the reading lacks (CPU on the very first read, a failed Temperature or Power Estimate) is left out.
pub fn machine_series(reading: &MachineReading) -> Vec<SeriesReading> {
    let mut series = Vec::new();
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

    let memory = &reading.memory;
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
            "cpu_temperature_package_celsius".into(),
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

/// The parts of the Machine that fail on their own while the rest of the reading succeeds, with why each failed
/// this round (`None` when it was read). The collector records these as the sections' statuses.
pub fn machine_section_errors(reading: &MachineReading) -> [(Section, Option<&SourceError>); 2] {
    [
        (Section::Temperature, reading.temperature.as_ref().err()),
        (Section::PowerEstimate, reading.power.as_ref().err()),
    ]
}

fn capitalise(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or(String::new(), |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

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
