# Machine fixtures

Two snapshots of `/proc`, taken 10 seconds apart, for the Machine source tests (Seam 2).

These are synthetic for now, with numbers chosen so the expected results can be worked out by hand:

- `stat`, aggregate `cpu` line: total jiffies go from 1000 to 1500 (+500) and idle + iowait from 800 to 1100 (+300). So the CPU was busy for 200 of 500, which is **40%**. `guest` and `guest_nice` are already counted in `user` and `nice`, so they are left out of the total.
- `meminfo`: MemTotal 11534336 kB (11 GiB) and MemAvailable 7340032 kB (7 GiB), so **4 GiB is used**.

Replace them with real snapshots from `homelab` when available (`cat /proc/stat /proc/meminfo`, twice, 10 s apart), and update the expected values in the tests.

## Temperature and Power Estimate

Used by `tests/machine_thermal.rs`. Synthetic as well, with the same files in both snapshots unless noted.

- `proc/uptime`: 100000.00 s before and 100010.00 s after, so the two reads are **10 s** apart. The elapsed time
  between reads comes from here, not from a wall clock.
- `sys/class/hwmon/hwmon0` is `acpitz`, reading 99000 (99 °C). It must never be reported.
- `sys/class/hwmon/hwmon1` is `coretemp`. Values are millidegrees:
  - `temp1` "Package id 0" = 55000, so the package is **55 °C**
  - `temp2`..`temp5` "Core 0".."Core 3" = 50000..53000, so **50, 51, 52 and 53 °C**

  On the host these hwmonN entries are symlinks into `/sys/devices`; here they are plain folders, and one test
  turns them into symlinks.
- `sys/class/powercap/intel-rapl:0`, every zone with `max_energy_range_uj` 262143328850 (the real value):

  | Zone | `name` | `energy_uj` before | after | Δ | Watts over 10 s |
  |---|---|---|---|---|---|
  | `intel-rapl:0` | package-0 | 1000000000 | 1060000000 | 60 J | **6 W** |
  | `intel-rapl:0:0` | core | 500000000 | 540000000 | 40 J | **4 W** |
  | `intel-rapl:0:1` | uncore | 100000000 | 105000000 | 5 J | **0.5 W** |

- **Wrap-around** is built by the test on top of these snapshots: the package counter is set to 262133328850
  (10 J below its max) before and 70000000 after. Δ = max − before + after = 10 J + 70 J = 80 J, so **8 W**.
- **Unreadable RAPL** is simulated by deleting `energy_uj` or a whole zone folder rather than by file
  permissions, because tests may run as root.
