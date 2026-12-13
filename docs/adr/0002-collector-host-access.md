# The collector gets narrow, read-only host access

The dashboard's collector runs in k3s but needs to see the Machine itself, so its container runs as root, outside gVisor, with exactly this access and nothing more: `/proc` and `/sys` mounted read-only (Usage, Temperature from `coretemp`, the Power Estimate from RAPL, whose energy counter only root can read); for Storage (filesystem space, what fills `/`, and Volume sizes), the host's `/boot` (with `/boot/efi` inside it), the containerd folder, the k3s local-path storage folder and `/var/log`, each mounted read-only at its own path under `/host`, but never the host's `/` as a whole; the host's SMART export folder `/var/lib/homelab-dashboard/smart` mounted read-only, for Drive Health and the SSD's Temperature (a host timer writes the drive's SMART data there, so the Pod gets no device and no capability, ADR-0003); and libvirt's read-only socket `/var/run/libvirt/libvirt-sock-ro`, to list VMs and their state. Every other workload in the homelab is locked down, so this exception is deliberate: without it the dashboard cannot see heat, power, drive wear or Home Assistant.

## Storage: named host folders, not host `/`

The spec first asked for the host's whole `/`, read-only, with propagation from the host. The Pod mounts four host folders instead, at the same paths under `/host` (`HD_HOST_ROOT`):

- `/boot`, for statfs of `/boot` and `/boot/efi`. A hostPath mount is a recursive bind, so `/boot/efi`, mounted inside it at boot (before the Pod starts), comes with it.
- `/var/lib/rancher/k3s/agent/containerd` (images), `/var/lib/rancher/k3s/storage` (Volumes) and `/var/log` (logs), walked for what fills `/` and for Volume sizes. These are k3s's defaults; homelab-k3s moves neither.

Each is `readOnly` with `recursiveReadOnly: Enabled`, so filesystems mounted inside one are read-only too, not only its top. Kubernetes allows `recursiveReadOnly` only without mount propagation, so there is no `HostToContainer`. It isn't needed, because these mounts exist before the Pod starts. If `/boot` or `/boot/efi` is ever remounted, restart the Pod.

statfs of `/` goes through `/host` itself, which is the container's own root filesystem, an overlay. Linux answers statfs on an overlay for its upper layer, which containerd keeps in its folder on the host's `/`, the same folder walked for images. So it answers for the host's `/` exactly when that folder lives on `/`, which is also what makes "what fills `/`" mean anything.

Why not the host's `/` as a whole, which is simpler and needs no new mount for each new folder:

- **A read-only mount doesn't stop `connect()` on a Unix socket.** With the host's `/` comes its `/run`, and root in the container owns containerd's socket, libvirt's read-write socket and the kubelet's sockets. Through containerd's socket it could start a privileged container and take over the Machine. No capability is needed for that, so dropping them all doesn't help.
- It would also make every file on the disk readable: k3s's admin kubeconfig and server token, and other Pods' Secret volumes and ServiceAccount tokens under `/var/lib/kubelet/pods`. That would defeat the ClusterRole's "no Secrets".

The named folders still give read access to every Volume's data and every image layer. That is the price of measuring them, and it is accepted.

## Considered Options

- **Grant `nodes/proxy` and read the kubelet's volume stats** for Volume sizes and node filesystem space: rejected. `nodes/proxy` opens the whole kubelet API, including running commands in any Pod, which is far more than reading a disk. The kubelet also reports neither `/boot`, `/boot/efi`, what fills `/` nor the unallocated LVM space, so host access would be needed anyway.
- **Mount the host's `/` read-only** (recursively, or with `HostToContainer` propagation and plain `readOnly`, which leaves `/boot`, `/sys` and the rest writable for root): rejected, it reaches the container runtime's socket (see above).
- **Mount the host's `/` and hide `/run` and `/var/lib/kubelet` under empty volumes**: rejected. It blocks a list of known dangers rather than allowing a list of needed folders, and any socket elsewhere on the disk would slip through.
- **NVMe health log with `CAP_SYS_ADMIN`**: planned before we learned the drive is a SATA SSD with no NVMe interface.
- **Load the `drivetemp` kernel module** so the SSD's temperature appears in `hwmon`: rejected, SMART already gives it with no host change.
- **Find VMs through qemu processes in `/proc`**: rejected, it cannot see a VM that is shut off, which is the state we most want to show.
- **Run the collector as a systemd service on the host**: rejected, it would bypass GitOps.
- **The raw SSD device `/dev/sda` with `CAP_SYS_RAWIO`**, for SMART: replaced by the host's SMART export, see ADR-0003.
