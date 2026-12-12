//! Network throughput of the Machine's real interfaces, from the host's network namespace.

use super::usage::per_second;

/// One real network interface of the Machine, such as `br0` or `tailscale0`.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct NetworkInterface {
    pub name: String,
    /// `None` on the first read, for an interface that just appeared, or when its counters went backwards.
    pub throughput: Option<NetworkThroughput>,
}

/// Bytes per second through a network interface.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct NetworkThroughput {
    pub in_bytes_per_second: f64,
    pub out_bytes_per_second: f64,
}

/// Prefixes of virtual interfaces: container, overlay and VM plumbing whose traffic is already counted on a real one.
const VIRTUAL_PREFIXES: [&str; 5] = ["veth", "flannel", "cni", "docker0", "virbr"];

/// Byte counters of one interface.
#[derive(Clone, Debug)]
pub(super) struct InterfaceCounters {
    name: String,
    bytes_in: u64,
    bytes_out: u64,
}

/// The real interfaces in `/proc/<pid>/net/dev`, skipping loopback and virtual ones.
pub(super) fn parse_net_dev(net_dev: &str) -> Vec<InterfaceCounters> {
    net_dev
        .lines()
        .filter_map(|line| {
            let (name, counters) = line.split_once(':')?;
            let name = name.trim();
            if name == "lo" || VIRTUAL_PREFIXES.iter().any(|v| name.starts_with(v)) {
                return None;
            }
            // Receive bytes is the first field, transmit bytes the ninth.
            let fields: Vec<&str> = counters.split_whitespace().collect();
            Some(InterfaceCounters {
                name: name.to_owned(),
                bytes_in: fields.first()?.parse().ok()?,
                bytes_out: fields.get(8)?.parse().ok()?,
            })
        })
        .collect()
}

/// Each interface in `now`, with its throughput since `before` over `elapsed_seconds`.
pub(super) fn throughput(
    before: &[InterfaceCounters],
    now: &[InterfaceCounters],
    elapsed_seconds: Option<f64>,
) -> Vec<NetworkInterface> {
    now.iter()
        .map(|now| {
            let throughput = before
                .iter()
                .find(|b| b.name == now.name)
                .zip(elapsed_seconds)
                .and_then(|(before, seconds)| {
                    Some(NetworkThroughput {
                        in_bytes_per_second: per_second(before.bytes_in, now.bytes_in, seconds)?,
                        out_bytes_per_second: per_second(before.bytes_out, now.bytes_out, seconds)?,
                    })
                });
            NetworkInterface {
                name: now.name.clone(),
                throughput,
            }
        })
        .collect()
}
