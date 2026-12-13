# homelab-dashboard

A read-only status page for the homelab. Terms are defined in `GLOSSARY.md`, decisions in `docs/adr/`.

## Run locally

```sh
HD_HOST_ROOT=/ HD_DB_PATH=./dashboard.sqlite cargo run
```

It serves on `HD_LISTEN` (default `0.0.0.0:8080`). See `src/main.rs` for every setting.

## Image

Every push to `main` publishes `ghcr.io/cicdamen-infra/homelab-dashboard` for `linux/amd64`, tagged `:main` and `:sha-<12-char commit>` (`.github/workflows/publish.yml`). homelab-k3s deploys it. The Pod needs:

- port 8080, with `GET /health` as liveness and readiness probe. It answers 503 until the first collector round finishes, and again if the collector stalls, so a stalled collector restarts the Pod.
- a writable volume at `/data` for the SQLite history (`HD_DB_PATH`, default `/data/dashboard.sqlite`)
- host `/proc` and `/sys` mounted read-only, and `HD_HOST_ROOT` set to the directory they are mounted under
- to run as root, outside gVisor, with all other capabilities dropped (ADR-0002)
- a ServiceAccount token (`automountServiceAccountToken: true`) bound to a read-only ClusterRole that can get, list and watch Pods, ReplicaSets, Jobs, `agents.x-k8s.io` Sandboxes, `argoproj.io` Applications and `metrics.k8s.io` pods, and egress to the Kubernetes API. Without it only the Apps show as unavailable. Run locally, outside a cluster, the Apps are always unavailable.

ADR-0002 also grants `/dev/sda` with `CAP_SYS_RAWIO` and libvirt's read-only socket; add those when the Sources that read them land.
