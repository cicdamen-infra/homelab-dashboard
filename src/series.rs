//! Series: the numbers the dashboard keeps history for. Every Series the collector records is stored, served by the
//! JSON API and drawn as a sparkline on the overview, with no further code.
//!
//! To add a Series of the Machine: add a field to [`MachineReading`] (and its parsing in the Machine source), then
//! push one [`SeriesReading`] for it in [`machine_series`]. That is the only place a Machine Series is named
//! (its metric), labelled and given a unit.

use serde::Serialize;

use crate::sources::MachineReading;

/// One reading of a Series: its value at one moment, with how to show it.
#[derive(Clone, Debug, PartialEq)]
pub struct SeriesReading {
    /// Stable key of the Series within its subject, such as `cpu_percent`. Used in URLs and in the store, so it must
    /// stay the same across releases; use only `a-z`, `0-9` and `_`.
    pub metric: String,
    /// What the owner reads next to the sparkline, such as "CPU".
    pub label: String,
    pub unit: Unit,
    pub value: f64,
}

impl SeriesReading {
    pub fn new(
        metric: impl Into<String>,
        label: impl Into<String>,
        unit: Unit,
        value: f64,
    ) -> Self {
        Self {
            metric: metric.into(),
            label: label.into(),
            unit,
            value,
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
}

impl Unit {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Unit::Percent => "percent",
            Unit::Bytes => "bytes",
        }
    }

    pub(crate) fn from_key(key: &str) -> Option<Self> {
        match key {
            "percent" => Some(Unit::Percent),
            "bytes" => Some(Unit::Bytes),
            _ => None,
        }
    }

    /// A value as the owner reads it, such as `37.5%` or `4.0 GiB`.
    pub fn format(self, value: f64) -> String {
        const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
        match self {
            Unit::Percent => format!("{value:.1}%"),
            Unit::Bytes => format!("{:.1} GiB", value / GIB),
        }
    }
}

/// Machine series the overview also shows as plain values, beside their sparklines.
pub const CPU_PERCENT: &str = "cpu_percent";
pub const MEMORY_USED_BYTES: &str = "memory_used_bytes";
pub const MEMORY_TOTAL_BYTES: &str = "memory_total_bytes";

/// Every Series in one reading of the Machine's Usage, in the order the overview shows them. A value the reading
/// lacks (CPU on the very first read) is left out.
pub fn machine_series(reading: &MachineReading) -> Vec<SeriesReading> {
    let memory = &reading.memory;
    let mut series = Vec::new();
    if let Some(cpu) = reading.cpu_percent {
        series.push(SeriesReading::new(CPU_PERCENT, "CPU", Unit::Percent, cpu));
    }
    series.push(SeriesReading::new(
        MEMORY_USED_BYTES,
        "Memory used",
        Unit::Bytes,
        memory.used_bytes() as f64,
    ));
    series.push(SeriesReading::new(
        MEMORY_TOTAL_BYTES,
        "Memory total",
        Unit::Bytes,
        memory.total_bytes as f64,
    ));
    series
}
