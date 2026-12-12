# The collector gets narrow, read-only host access

The dashboard's collector runs in k3s but needs to see the Machine itself, so its container runs as root, outside gVisor, with exactly this access and nothing more: `/proc` and `/sys` mounted read-only (Usage, Temperature from `coretemp`, the Power Estimate from RAPL, whose energy counter only root can read); the raw SSD device `/dev/sda` with `CAP_SYS_RAWIO`, to read SMART data for Drive Health and the SSD's Temperature; and libvirt's read-only socket `/var/run/libvirt/libvirt-sock-ro`, to list VMs and their state. Every other workload in the homelab is locked down, so this exception is deliberate: without it the dashboard cannot see heat, power, drive wear or Home Assistant.

## Considered Options

- **NVMe health log with `CAP_SYS_ADMIN`**: planned before we learned the drive is a SATA SSD with no NVMe interface.
- **Load the `drivetemp` kernel module** so the SSD's temperature appears in `hwmon`: rejected, SMART already gives it with no host change.
- **Find VMs through qemu processes in `/proc`**: rejected, it cannot see a VM that is shut off, which is the state we most want to show.
- **Run the collector as a systemd service on the host**: rejected, it would bypass GitOps.
