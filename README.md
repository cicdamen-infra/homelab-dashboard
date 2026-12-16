# homelab-dashboard

A read-only status page for the homelab. Terms are defined in `GLOSSARY.md`, decisions in `docs/adr/`.

## Run locally

```sh
HD_HOST_ROOT=/ HD_DB_PATH=./dashboard.sqlite cargo run
```

It serves on `HD_LISTEN` (default `0.0.0.0:8080`). See `src/main.rs` for every setting.

## Image

Every push to `main` publishes `ghcr.io/cicdamen-infra/homelab-dashboard` for `linux/amd64`, tagged `:main` and `:sha-<12-char commit>` (`.github/workflows/publish.yml`). homelab-k3s deploys it. The Pod needs:

- `HD_USERNAME` and `HD_PASSWORD` from a Secret: the login every page and the JSON API ask for (HTTP Basic auth, ADR-0005). `/health` needs none. Without them the dashboard has no login and logs so at startup; with only one, it refuses to start.
- port 8080, with `GET /health` as liveness and readiness probe. It answers 503 until the first collector round finishes, and again if the collector stalls, so a stalled collector restarts the Pod.
- a writable volume at `/data` for the SQLite history (`HD_DB_PATH`, default `/data/dashboard.sqlite`)
- host `/proc` and `/sys` mounted read-only at `HD_HOST_ROOT` (such as `/host/proc` and `/host/sys` for `/host`), and for Storage the host's `/boot`, `/var/lib/rancher/k3s/agent/containerd`, `/var/lib/rancher/k3s/storage` and `/var/log` at the same paths under it, all recursively read-only and never the host's `/` as a whole (ADR-0002)
- the host's SMART export folder `/var/lib/homelab-dashboard/smart` mounted read-only at `smart/` under `HD_HOST_ROOT`, so the file is `HD_SMART_FILE` (default `$HD_HOST_ROOT/smart/smartctl.json`). A host timer rewrites it every 5 minutes with `smartctl --json --all /dev/sda` output (homelab-k3s `hosts/homelab/install-smart-export.sh`, ADR-0003); the Pod never touches the drive. Mount the folder, not the file: the export replaces the file by renaming, which a file mount wouldn't follow. Without the file, or when it is over 15 minutes old, only Drive Health (and the SSD's Temperature) shows unavailable.
- to run as root, outside gVisor, with all other capabilities dropped (ADR-0002)
- a ServiceAccount token (`automountServiceAccountToken: true`) bound to a read-only ClusterRole that can at least list Pods, PersistentVolumeClaims, ReplicaSets, Jobs, `agents.x-k8s.io` Sandboxes, `argoproj.io` Applications and `metrics.k8s.io` pods, and egress to the Kubernetes API. Without it only the Apps show as unavailable. Run locally, outside a cluster, the Apps are always unavailable.
- libvirt's read-only socket, host `/var/run/libvirt/libvirt-sock-ro`, mounted read-only, and `HD_LIBVIRT_SOCKET`
  set to where it is mounted (default `/var/run/libvirt/libvirt-sock-ro`). The libvirt source runs the image's
  `virsh` with `--readonly` against it, and refuses any socket whose name doesn't end in `-sock-ro`.

