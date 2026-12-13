# libvirt fixtures

Recorded on `homelab` by the owner, for the libvirt source tests (`tests/libvirt_source.rs`, Seam 2):

- `domstats.txt`: `virsh -r domstats --raw`, which is exactly what the source runs and parses. One VM, `haos`,
  running (`state.state=1`), with 2 vCPUs, one network interface (`vnet3`) and one disk (`sda`).
- `domains.txt`: `virsh -r list --all`, for reference: `haos` is the only VM.

Expected values from `domstats.txt`:

- **Memory used** is `balloon.rss` (the VM's resident set on the Machine): 1390404 KiB. **Memory total** is
  `balloon.current`: 2097152 KiB (2 GiB).
- CPU % and throughput need two reads. The tests build the second one from the recording, 10 seconds later, by adding
  to its counters:
  - `cpu.time` +5 000 000 000 ns: 5 s of CPU in 10 s across 2 vCPUs is **25%** (of the VM's own vCPUs).
  - `block.0.rd.bytes` +20 MiB and `block.0.wr.bytes` +10 MiB: **2 MiB/s** read, **1 MiB/s** written.
  - `net.0.rx.bytes` +5 MiB and `net.0.tx.bytes` +1 MiB: **512 KiB/s** in, **102.4 KiB/s** out. libvirt reports
    interface counters as the VM sees them, so `rx` is traffic into the VM.
