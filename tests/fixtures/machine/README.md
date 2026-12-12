# Machine fixtures

Two snapshots of `/proc`, taken 10 seconds apart, for the Machine source tests (Seam 2).

These are synthetic for now, with numbers chosen so the expected results can be worked out by hand:

- `stat`, aggregate `cpu` line: total jiffies go from 1000 to 1500 (+500) and idle + iowait from 800 to 1100 (+300). So the CPU was busy for 200 of 500, which is **40%**. `guest` and `guest_nice` are already counted in `user` and `nice`, so they are left out of the total.
- `meminfo`: MemTotal 11534336 kB (11 GiB) and MemAvailable 7340032 kB (7 GiB), so **4 GiB is used**.

Replace them with real snapshots from `homelab` when available (`cat /proc/stat /proc/meminfo`, twice, 10 s apart), and update the expected values in the tests.

## Full Machine Usage

The tests in `tests/machine_usage.rs` copy a whole snapshot tree (`before/`, `after/` or `reset/`) into a temporary
root. The time between two reads is the difference of the first field of `proc/uptime`: 100000.00 s in `before` and
100010.00 s in `after`, so **10 s**.

- `stat`, `cpu0`..`cpu3` lines: each line's fields add up, column by column, to the aggregate `cpu` line. Between
  `before` and `after` each core gets +125 jiffies; idle + iowait grows by 25, 75, 100 and 100. So the cores were busy
  100, 50, 25 and 25 of 125: **80%, 40%, 20% and 20%**. (Together +500 total and +300 idle, the aggregate's 40%.)
- `loadavg` in `before`: **0.50, 1.25 and 2.00**.
- `meminfo`: SwapTotal 4194304 kB (**4 GiB**) and SwapFree 3145728 kB (3 GiB), so **1 GiB of swap is used**.
- `uptime` in `after`: **100010 s**.
- `1/net/dev` is the host's network namespace, seen through process 1; `net/dev` is the container's own, with only
  `lo` and `eth0` and other numbers, so a test seeing `eth0` would catch reading the wrong one. Of the host's
  interfaces `lo`, `veth1a2b3c`, `flannel.1`, `cni0`, `docker0` and `virbr0` are skipped (all but `docker0` also grow, by
  777777 bytes), leaving **`br0` and `tailscale0`**. Between `before` and `after`:
  - `br0` receives +10000000 and sends +5000000 bytes: **1000000 B/s in and 500000 B/s out**.
  - `tailscale0` receives +1000000 and sends +200000 bytes: **100000 B/s in and 20000 B/s out**.
- `diskstats`: `sda` reads +20480 sectors and writes +40960 sectors, × 512 bytes = 10 MiB and 20 MiB, so
  **1048576 B/s read and 2097152 B/s written**. `sda1` and `loop0` change by other amounts and must be ignored.
- `reset/` is `after` with the counters of `br0` (1000 and 2000 bytes) and `sda` (100 sectors each) below those of
  `before`, as when an interface is recreated: those give **no throughput**, while `tailscale0` still has one.

Real snapshots from `homelab` would also need `cat /proc/uptime /proc/loadavg /proc/diskstats /proc/1/net/dev`.
