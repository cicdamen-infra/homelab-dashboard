# Machine fixtures

Two snapshots of `/proc`, taken 10 seconds apart, for the Machine source tests (Seam 2).

These are synthetic for now, with numbers chosen so the expected results can be worked out by hand:

- `stat`, aggregate `cpu` line: total jiffies go from 1000 to 1500 (+500) and idle + iowait from 800 to 1100 (+300). So the CPU was busy for 200 of 500, which is **40%**. `guest` and `guest_nice` are already counted in `user` and `nice`, so they are left out of the total.
- `meminfo`: MemTotal 11534336 kB (11 GiB) and MemAvailable 7340032 kB (7 GiB), so **4 GiB is used**.

Replace them with real snapshots from `homelab` when available (`cat /proc/stat /proc/meminfo`, twice, 10 s apart), and update the expected values in the tests.
