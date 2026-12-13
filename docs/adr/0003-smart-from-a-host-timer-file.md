# Read SMART data from a file a host timer writes

Drive Health and the SSD's Temperature come from ATA SMART on `/dev/sda`. The dashboard Pod doesn't touch the drive.
A systemd timer on the host runs `smartctl --json --all /dev/sda` every 5 minutes and writes the output to
`/var/lib/homelab-dashboard/smart/smartctl.json` (homelab-k3s `hosts/homelab/install-smart-export.sh`). The output
goes to a temp file in the same folder first and is then renamed over the old file, so a reader never sees half a
file. The Pod mounts that **folder** read-only and parses the file. It mounts the folder rather than the file
because a file bind mount would keep pointing at the old inode after each rename. smartctl's exit status is a
bitmask, so the export writes the JSON on any status and the dashboard reads `smartctl.exit_status` from it. Only
bits 0 and 1 mean nothing was read. Bit 3 (the drive says it is failing) is shown as a FAILED self-assessment, not
as an error. The file's modification time is when the reading was taken. Once it is more than 15 minutes old
(`SMART_STALE_AFTER`, two missed runs), Drive Health shows "unavailable: not updated since <time>". If the file is
missing, Drive Health shows "unavailable" with a pointer to the install script.

The Pod first got `/dev/sda` as a hostPath with `CAP_SYS_RAWIO`. That doesn't work, and it wouldn't be safe if it
did. A hostPath device node isn't added to the container's device cgroup, so a non-privileged container can't open
it. `readOnly` on the mount doesn't stop the device from being opened for writing. And `CAP_SYS_RAWIO` allows any
ATA passthrough command, writes included.

## Considered Options

- **A device plugin** (such as generic-device-plugin) exposing `/dev/sda` with permission `r`, plus
  `CAP_SYS_RAWIO`: gets the device into the cgroup, but the Pod still holds a capability that can send any ATA
  command, and the plugin is one more DaemonSet to run.
- **CDI or DRA** through containerd 2.x: same result as the device plugin, with more setup.
- **`privileged: true`**: works, but grants every device and every capability, against ADR-0002.
- **A host timer writing a file** (chosen): the Pod gets no device and no capability. Only the host's sandboxed
  systemd service (read-only system, `/dev/sda` the only device, `CAP_SYS_RAWIO` the only capability, no network) talks to the drive.

## Consequences

- Readings are up to 5 minutes old. Drive wear and error counters change over days, so that is fine, but the SSD's
  Temperature sparkline moves in 5-minute steps.
- Installing the export is a manual host step, outside GitOps, like gVisor. Until it runs, Drive Health shows
  "unavailable".
- The image needs no smartmontools, so it stays distroless.
- smartctl rather than our own `SG_IO` code still reads the drive. It handles the SCSI-to-ATA translation and the
  attribute table, and the recorded output the smoke test reads is exactly what the dashboard parses.
