# SMART fixtures

`smartctl.json` is the owner's real `smartctl -j -a /dev/sda` output from `homelab` (TWSC TSC10N512-H2T70S, smartctl
7.4), with the serial number and WWN removed. The owner reviewed it before it was checked in.

The host's SMART export (homelab-k3s `hosts/homelab/install-smart-export.sh`) runs the same command,
`smartctl --json --all /dev/sda`, and writes its output to the file the dashboard reads, so this recording is exactly
what the dashboard parses in production. `tests/smart_source.rs` expects, from this recording:

- attribute 194 (Temperature): **47** °C
- attribute 9 (power-on hours): **15468**
- attribute 169 (remaining life, vendor attribute): **100**
- error counters 5, 197, 198, 175, 176, 181, 182 and 199: all **0**
- self-assessment: **PASSED**

The spec and issue #10 quote 48 °C and 15443 hours: those are from an earlier reading of the same drive.
