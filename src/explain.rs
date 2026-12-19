//! Explanations: what a shown value means, in plain words, behind the ⓘ button beside it.
//!
//! Each [`Explanation`] has a key; the page puts a button beside a value naming that key, and the explanation itself
//! once at the end of the page (see `web::explanations`). A Series finds its explanation by its metric with
//! [`for_metric`], so a new Series of a known kind (another core, another network interface) gets one with no code.
//! To explain a new kind of value: add an entry to [`ALL`], and match its metric in [`for_metric`] or name its key
//! where the page shows it.

use crate::level::Threshold;

/// What one kind of value means.
pub struct Explanation {
    /// Names the explanation in the page (`info-{key}`); use only `a-z`, `0-9` and `_`.
    pub key: &'static str,
    /// The heading of the explanation.
    pub title: &'static str,
    /// What the value means, in a few plain sentences.
    pub text: &'static str,
    /// Where the value turns amber and red, said under the text.
    pub threshold: Option<Threshold>,
}

const fn explain(key: &'static str, title: &'static str, text: &'static str) -> Explanation {
    Explanation {
        key,
        title,
        text,
        threshold: None,
    }
}

const fn with_threshold(explanation: Explanation, threshold: Threshold) -> Explanation {
    Explanation {
        threshold: Some(threshold),
        ..explanation
    }
}

/// Every explanation there is.
pub const ALL: &[Explanation] = &[
    // The Headline.
    explain(
        "headline_cpu",
        "CPU",
        "How busy the processor is right now, across all its cores together. 100% means every core is working \
         flat out. Short spikes are normal; staying high for a long time means something is working hard.",
    ),
    with_threshold(
        explain(
            "headline_memory",
            "Memory",
            "How much of the Machine's memory (RAM) programs are using. Memory the system only borrows as a cache, \
             and can give back at once, does not count. When memory runs out, programs slow down or get killed.",
        ),
        Threshold::Memory,
    ),
    with_threshold(
        explain(
            "headline_root_full",
            "/ full",
            "How much of the main disk is used. \"/\" (say \"root\") is the filesystem the operating system, \
             container images, Volumes and logs all live on. 40% full means 40% of its space is taken and 60% is \
             still free. At 100% nothing can save data any more and apps start to fail.",
        ),
        Threshold::Filesystem,
    ),
    with_threshold(
        explain(
            "headline_cpu_temperature",
            "CPU temperature",
            "How hot the processor chip is. Under load it warms up, which is fine; around 100 °C it slows itself \
             down to stay safe. Staying hot usually means dust, a failing fan or a long heavy load.",
        ),
        Threshold::CpuTemperature,
    ),
    with_threshold(
        explain(
            "headline_ssd_life",
            "SSD life",
            "How much of its life the SSD (the Machine's disk) says it has left. An SSD wears out a little with \
             every write; 100% is new, 0% is worn out. Below the value, the drive's own pass/fail verdict.",
        ),
        Threshold::RemainingLife,
    ),
    explain(
        "headline_apps",
        "Apps healthy",
        "How many Apps are fine, out of all of them. An App is fine when Argo CD says it is Synced (running what \
         Git says it should) and Healthy (its parts are up and working). Red when any App is not.",
    ),
    explain(
        "headline_vms",
        "VMs running",
        "How many virtual machines, such as Home Assistant, are running, out of all of them. Red when any is not.",
    ),
    // CPU.
    explain(
        "cpu",
        "CPU",
        "How busy the processor is, as a share of all its cores together. 100% means every core is fully busy. \
         For a VM, it is a share of the cores the VM was given.",
    ),
    explain(
        "cpu_core",
        "Core",
        "How busy one single core of the processor is. A program that can only use one core shows up as one core \
         near 100% while the rest stay quiet.",
    ),
    explain(
        "load_average",
        "Load average",
        "How many tasks, on average, were running or waiting for the CPU over the last 1, 5 or 15 minutes. Compare \
         it with the number of cores (one Core tile each): below that, the CPU keeps up; above it, tasks are \
         queueing and things feel slow.",
    ),
    explain(
        "uptime",
        "Uptime",
        "How long the Machine has been running since it last started. It drops back to zero after a reboot or a \
         power cut.",
    ),
    // Memory and swap.
    with_threshold(
        explain(
            "memory_in_use",
            "Memory in use",
            "How much of the memory (RAM) is in use, as a share of all of it. Memory only borrowed as a cache, which \
             the system gives back as soon as a program needs it, does not count.",
        ),
        Threshold::Memory,
    ),
    explain(
        "memory_used",
        "Memory used",
        "How much memory (RAM) is in use, in bytes. For a VM, it is how much of the Machine's memory the VM holds.",
    ),
    explain(
        "memory_total",
        "Memory total",
        "How much memory (RAM) there is in all.",
    ),
    explain(
        "swap",
        "Swap",
        "Swap is space on the disk used as overflow when memory (RAM) is full. It is much slower than RAM. A \
         little swap in use is normal; swap that keeps growing means the Machine is short of memory.",
    ),
    // Network and disk.
    explain(
        "network",
        "Network in and out",
        "How much data arrives (in) and leaves (out) each second over a network connection. The names are the \
         Machine's network interfaces: the physical port, and the virtual ones the cluster and VMs use.",
    ),
    explain(
        "disk_io",
        "Disk read and write",
        "How much data is read from and written to the disk each second. This is activity, not space: it shows \
         how hard the disk is working, not how full it is.",
    ),
    // Temperature and power.
    with_threshold(
        explain(
            "cpu_temperature",
            "CPU temperature",
            "How hot the processor is. \"CPU package\" is the whole chip; the core readings are its parts. Around \
             100 °C the CPU slows itself down to stay safe.",
        ),
        Threshold::CpuTemperature,
    ),
    explain(
        "ssd_temperature",
        "SSD temperature",
        "How hot the SSD (the Machine's disk) is, by its own sensor. SSDs are happiest below about 70 °C.",
    ),
    explain(
        "power",
        "Power Estimate",
        "How much electricity the processor uses, in watts, as the chip reports it. Package is the whole chip, \
         Core its computing cores, Uncore the rest of the chip (such as its cache). It is not what the whole \
         Machine draws from the wall socket, which is more.",
    ),
    // Storage.
    with_threshold(
        explain(
            "fs_full",
            "Full",
            "How much of a filesystem's space is used. 40% full means 40% is taken and 60% is still free. \"/\" is \
             the main filesystem, where the operating system, container images, Volumes and logs live; \"/boot\" \
             holds what the Machine needs to start. At 100% nothing can save data any more.",
        ),
        Threshold::Filesystem,
    ),
    explain(
        "fs_space",
        "Used, free and total",
        "How much space of a filesystem is taken, how much is still free, and how big it is. Used and free add up \
         to a little less than total: a small part is kept back for the system in case the disk fills up.",
    ),
    explain(
        "unallocated",
        "Unallocated disk space",
        "Space on the disk not given to any filesystem yet. It is spare: when \"/\" gets full, this space can be \
         added to it.",
    ),
    explain(
        "root_parts",
        "What fills /",
        "What takes up the space on \"/\". Container images are the downloaded programs the Apps run from; \
         Volumes are the Apps' saved data; Logs are records programs write about what they do; Other is the \
         operating system and everything else.",
    ),
    // Drive Health.
    explain(
        "self_assessment",
        "Self-assessment",
        "The SSD's own verdict on whether it is healthy: PASSED or FAILED. FAILED means the drive expects to fail \
         soon: back up its data and replace it.",
    ),
    explain(
        "power_on_hours",
        "Power-on hours",
        "How many hours in all the SSD has been switched on, over its whole life.",
    ),
    with_threshold(
        explain(
            "remaining_life",
            "Remaining life",
            "How much of its life the SSD says it has left: 100% is new, 0% is worn out. An SSD wears a little with \
             every write. This drive's makers don't document the value, so treat it as a rough guide.",
        ),
        Threshold::RemainingLife,
    ),
    with_threshold(
        explain(
            "error_counter",
            "Error counters",
            "How many times, over its whole life, the SSD has hit a kind of error: parts of it it had to stop using \
             (sectors), writes or erases that failed on its chips, or garbled data on its cable (CRC). On a healthy \
             drive these stay at 0. One that rises means the drive is in trouble: back up its data.",
        ),
        Threshold::ErrorCounter,
    ),
    // Apps, Pods and Volumes.
    explain(
        "app_cpu",
        "App CPU",
        "How much processor time the App's Pods use together, in cores. 1 core is one CPU core fully busy; 1000 \
         millicores make 1 core, so 50 millicores is 5% of one core.",
    ),
    explain(
        "app_memory",
        "App memory",
        "How much memory (RAM) the App's Pods use together.",
    ),
    explain(
        "app_status",
        "Status",
        "What Argo CD says about the App. Synced: it runs what Git says it should (OutOfSync: it differs). \
         Healthy: all its parts are up and working (Progressing: still starting; Degraded: something is broken).",
    ),
    with_threshold(
        explain(
            "volume_full",
            "Full",
            "How much of the Volume's space is used, out of the size it asked for (its capacity). A Volume is where \
             an App keeps its saved data. When it is full, the App can no longer save.",
        ),
        Threshold::Volume,
    ),
    explain(
        "pod_phase",
        "Phase",
        "Where the Pod is in its life: Pending (waiting to start), Running, Succeeded (finished its job) or \
         Failed. In brackets, why a container is waiting, such as CrashLoopBackOff: it keeps crashing and being \
         restarted.",
    ),
    explain(
        "pod_restarts",
        "Restarts",
        "How many times the Pod's containers have been restarted, usually because they crashed. A few over a long \
         time is fine; a number that keeps climbing means something is wrong.",
    ),
];

/// The explanation named `key`.
pub fn by_key(key: &str) -> Option<&'static Explanation> {
    ALL.iter().find(|e| e.key == key)
}

/// The explanation of the Series `metric`, of the Machine, an App or a VM, if there is one.
pub fn for_metric(metric: &str) -> Option<&'static Explanation> {
    let key = match metric {
        "cpu_percent" => "cpu",
        "uptime_seconds" => "uptime",
        "memory_used_percent" => "memory_in_use",
        "memory_used_bytes" => "memory_used",
        "memory_total_bytes" => "memory_total",
        "disk_unallocated_bytes" => "unallocated",
        "ssd_temperature_celsius" => "ssd_temperature",
        "ssd_power_on_hours" => "power_on_hours",
        "ssd_remaining_life_percent" => "remaining_life",
        "cpu_cores" => "app_cpu",
        "memory_bytes" => "app_memory",
        m if m.starts_with("cpu_temperature_") => "cpu_temperature",
        m if m.starts_with("cpu") && m.ends_with("_percent") => "cpu_core",
        m if m.starts_with("load_average_") => "load_average",
        m if m.starts_with("swap_") => "swap",
        m if m.starts_with("net_") => "network",
        m if m.starts_with("disk_") && m.ends_with("_bytes_per_second") => "disk_io",
        m if m.starts_with("power_") => "power",
        m if m.starts_with("fs_") && m.ends_with("_used_percent") => "fs_full",
        m if m.starts_with("fs_") => "fs_space",
        m if m.starts_with("root_") => "root_parts",
        m if m.starts_with("ssd_error_counter_") => "error_counter",
        _ => return None,
    };
    by_key(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_unique_and_fit_an_id() {
        for (i, e) in ALL.iter().enumerate() {
            assert!(
                e.key
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                "{}",
                e.key
            );
            assert!(
                ALL[i + 1..].iter().all(|other| other.key != e.key),
                "{} twice",
                e.key
            );
        }
    }

    #[test]
    fn every_kind_of_series_is_explained() {
        for (metric, key) in [
            ("cpu_percent", "cpu"),
            ("cpu3_percent", "cpu_core"),
            ("load_average_15m", "load_average"),
            ("swap_used_percent", "swap"),
            ("net_enp1s0_in_bytes_per_second", "network"),
            ("net_out_bytes_per_second", "network"),
            ("disk_sda_read_bytes_per_second", "disk_io"),
            ("disk_write_bytes_per_second", "disk_io"),
            ("disk_unallocated_bytes", "unallocated"),
            ("cpu_temperature_package_celsius", "cpu_temperature"),
            ("cpu_temperature_core_0_celsius", "cpu_temperature"),
            ("power_uncore_watts", "power"),
            ("fs_boot_efi_used_percent", "fs_full"),
            ("fs_root_free_bytes", "fs_space"),
            ("root_logs_bytes", "root_parts"),
            ("ssd_error_counter_199", "error_counter"),
        ] {
            assert_eq!(for_metric(metric).map(|e| e.key), Some(key), "{metric}");
        }
    }
}
