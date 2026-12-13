//! Parsing `virsh domstats --raw`, and turning two reads' counters into a VM's Usage.
//!
//! The output is one block per domain: a `Domain: '<name>'` line, then indented `key=value` lines. A shut-off
//! domain has little more than `state.state`.

use std::collections::HashMap;

use super::{VmState, VmUsage};
use crate::sources::SourceError;
use crate::sources::{DiskThroughput, NetworkThroughput};

/// One VM in the output (a libvirt domain).
#[derive(Debug)]
pub(super) struct Listed {
    pub(super) name: String,
    pub(super) state: VmState,
    pub(super) counters: Counters,
}

/// A VM's counters at one read. A value the output lacks is `None`.
#[derive(Clone, Debug, Default)]
pub(super) struct Counters {
    vcpus: Option<u32>,
    /// CPU time used, in nanoseconds.
    cpu_ns: Option<u64>,
    /// Resident set of the VM's process, in bytes.
    rss_bytes: Option<u64>,
    /// Memory the VM was given, in bytes.
    memory_bytes: Option<u64>,
    /// Sums across all disks.
    read_bytes: Option<u64>,
    write_bytes: Option<u64>,
    /// Sums across all network interfaces, as the VM sees them.
    in_bytes: Option<u64>,
    out_bytes: Option<u64>,
}

impl Counters {
    /// The Usage these counters show, compared with `before` (the previous read's counters and the seconds since).
    /// A rate whose counter is missing, or went backwards (the VM restarted), is `None`.
    pub(super) fn usage(&self, before: Option<(&Counters, f64)>) -> VmUsage {
        let rate = |now: fn(&Counters) -> Option<u64>| {
            let (before, seconds) = before?;
            Some(now(self)?.checked_sub(now(before)?)? as f64 / seconds)
        };
        let vcpus = self.vcpus.unwrap_or(0);
        let cpu_percent = rate(|c| c.cpu_ns)
            .filter(|_| vcpus > 0)
            .map(|ns_per_second| ns_per_second / 1e9 / f64::from(vcpus) * 100.0);
        let disk = rate(|c| c.read_bytes)
            .zip(rate(|c| c.write_bytes))
            .map(|(read, write)| DiskThroughput {
                read_bytes_per_second: read,
                write_bytes_per_second: write,
            });
        let network = rate(|c| c.in_bytes)
            .zip(rate(|c| c.out_bytes))
            .map(|(inbound, outbound)| NetworkThroughput {
                in_bytes_per_second: inbound,
                out_bytes_per_second: outbound,
            });
        VmUsage {
            vcpus,
            cpu_percent,
            memory_used_bytes: self.rss_bytes,
            memory_total_bytes: self.memory_bytes,
            disk,
            network,
        }
    }
}

/// Every VM in `virsh domstats --raw` output, in its order.
pub(super) fn parse(output: &str) -> Result<Vec<Listed>, SourceError> {
    let mut blocks: Vec<(String, HashMap<&str, &str>)> = Vec::new();
    for line in output.lines() {
        if let Some(rest) = line.strip_prefix("Domain: ") {
            let name = rest
                .strip_prefix('\'')
                .and_then(|r| r.strip_suffix('\''))
                .ok_or_else(|| SourceError(format!("bad domstats line {line:?}")))?;
            blocks.push((name.to_string(), HashMap::new()));
        } else if let Some((key, value)) = line.trim().split_once('=') {
            let (_, fields) = blocks.last_mut().ok_or_else(|| {
                SourceError(format!("domstats value before any domain: {line:?}"))
            })?;
            fields.insert(key, value);
        }
    }
    blocks
        .into_iter()
        .map(|(name, fields)| {
            let number = |key: &str| fields.get(key).and_then(|v| v.parse::<u64>().ok());
            let state = number("state.state")
                .ok_or_else(|| SourceError(format!("no state for domain {name:?}")))?;
            let sum = |group: &str, field: &str| {
                let count = number(&format!("{group}.count"))?;
                (0..count)
                    .map(|i| number(&format!("{group}.{i}.{field}")))
                    .sum::<Option<u64>>()
            };
            Ok(Listed {
                state: VmState::from_libvirt(state),
                counters: Counters {
                    vcpus: number("vcpu.current").and_then(|n| u32::try_from(n).ok()),
                    cpu_ns: number("cpu.time"),
                    rss_bytes: number("balloon.rss").map(|kib| kib * 1024),
                    memory_bytes: number("balloon.current").map(|kib| kib * 1024),
                    read_bytes: sum("block", "rd.bytes"),
                    write_bytes: sum("block", "wr.bytes"),
                    in_bytes: sum("net", "rx.bytes"),
                    out_bytes: sum("net", "tx.bytes"),
                },
                name,
            })
        })
        .collect()
}
