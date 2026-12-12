//! The Machine's full Usage beyond total CPU and memory: per-core CPU, load average, swap and uptime, plus network
//! and disk throughput from their own modules.

use std::time::Duration;

use super::disk::{self, DiskCounters, DiskThroughput};
use super::net::{self, InterfaceCounters, NetworkInterface};
use super::{CpuTimes, ProcMachineSource, parse_cpu_line};

/// Everything about the Machine's Usage beyond total CPU and memory. A value whose `/proc` file is missing or can't
/// be parsed is left out (`None`, or no interfaces) instead of failing the whole reading.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct UsageDetail {
    /// Busy % of each core, `cpu0` first. `None` on the first read, which has nothing to compare with.
    pub per_core_cpu_percent: Option<Vec<f64>>,
    pub load_average: Option<LoadAverage>,
    pub swap: Option<Swap>,
    /// Time since the Machine booted.
    pub uptime: Option<Duration>,
    /// Each real network interface, in `/proc/1/net/dev` order; empty if that file can't be read.
    pub network: Vec<NetworkInterface>,
    /// Read and write throughput of `sda`. `None` on the first read.
    pub disk: Option<DiskThroughput>,
}

/// Average number of runnable and waiting tasks over the last 1, 5 and 15 minutes, from `/proc/loadavg`.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct LoadAverage {
    pub one: f64,
    pub five: f64,
    pub fifteen: f64,
}

/// Swap of the Machine, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Swap {
    pub used_bytes: u64,
    pub total_bytes: u64,
}

/// Counters kept from one read to compare with at the next.
#[derive(Clone, Debug)]
pub(super) struct Counters {
    uptime: Option<Duration>,
    cores: Vec<CpuTimes>,
    interfaces: Vec<InterfaceCounters>,
    disk: Option<DiskCounters>,
}

impl ProcMachineSource {
    /// Read the full Usage. `stat` and `meminfo` are `/proc/stat` and `/proc/meminfo`, already read for the total CPU
    /// and memory.
    pub(super) fn read_usage(&self, stat: &str, meminfo: &str) -> UsageDetail {
        let now = Counters {
            uptime: self
                .read_proc("uptime")
                .ok()
                .as_deref()
                .and_then(parse_uptime),
            cores: parse_core_times(stat),
            // Process 1's view is the host's network namespace; `/proc/net/dev` would be the container's own.
            interfaces: self
                .read_proc("1/net/dev")
                .map(|dev| net::parse_net_dev(&dev))
                .unwrap_or_default(),
            disk: self
                .read_proc("diskstats")
                .ok()
                .as_deref()
                .and_then(disk::parse_diskstats),
        };
        let mut previous = self.previous_usage.lock().unwrap();
        let before = previous.as_ref();
        let elapsed_seconds = before
            .and_then(|before| Some((before.uptime?, now.uptime?)))
            .and_then(|(before, now)| now.checked_sub(before))
            .map(|elapsed| elapsed.as_secs_f64());

        let usage = UsageDetail {
            per_core_cpu_percent: before
                .and_then(|before| per_core_percent(&before.cores, &now.cores)),
            load_average: self
                .read_proc("loadavg")
                .ok()
                .as_deref()
                .and_then(parse_loadavg),
            swap: parse_swap(meminfo),
            uptime: now.uptime,
            network: net::throughput(
                before.map_or(&[], |before| &before.interfaces),
                &now.interfaces,
                elapsed_seconds,
            ),
            disk: before
                .and_then(|before| Some((before.disk?, now.disk?, elapsed_seconds?)))
                .and_then(|(before, now, seconds)| disk::throughput(before, now, seconds)),
        };
        *previous = Some(now);
        usage
    }
}

/// Jiffies of each `cpuN` line, in order.
fn parse_core_times(stat: &str) -> Vec<CpuTimes> {
    stat.lines()
        .filter(|l| {
            l.split_whitespace()
                .next()
                .and_then(|name| name.strip_prefix("cpu"))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .filter_map(|l| parse_cpu_line(l).ok())
        .collect()
}

/// Busy % of each core. `None` unless every core has one: the cores changed, or the counters went backwards.
fn per_core_percent(before: &[CpuTimes], now: &[CpuTimes]) -> Option<Vec<f64>> {
    if before.is_empty() || before.len() != now.len() {
        return None;
    }
    now.iter()
        .zip(before)
        .map(|(now, before)| now.busy_percent_since(*before))
        .collect()
}

/// The first three fields of `/proc/loadavg`.
fn parse_loadavg(loadavg: &str) -> Option<LoadAverage> {
    let mut fields = loadavg.split_whitespace().map(|f| f.parse().ok());
    Some(LoadAverage {
        one: fields.next()??,
        five: fields.next()??,
        fifteen: fields.next()??,
    })
}

/// `SwapTotal` and `SwapFree` of `/proc/meminfo`.
fn parse_swap(meminfo: &str) -> Option<Swap> {
    let bytes = |key: &str| {
        meminfo
            .lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))
            .and_then(|rest| rest.trim().strip_suffix("kB")?.trim().parse::<u64>().ok())
            .map(|kib| kib * 1024)
    };
    let total_bytes = bytes("SwapTotal")?;
    Some(Swap {
        used_bytes: total_bytes.saturating_sub(bytes("SwapFree")?),
        total_bytes,
    })
}

/// The first field of `/proc/uptime`: seconds since boot.
fn parse_uptime(uptime: &str) -> Option<Duration> {
    let seconds: f64 = uptime.split_whitespace().next()?.parse().ok()?;
    Duration::try_from_secs_f64(seconds).ok()
}

/// How fast a counter grew from `before` to `now` over `seconds`. `None` when no time passed or the counter went
/// backwards (a reboot, or an interface that was recreated).
pub(super) fn per_second(before: u64, now: u64, seconds: f64) -> Option<f64> {
    let grown = now.checked_sub(before)?;
    (seconds > 0.0).then(|| grown as f64 / seconds)
}
