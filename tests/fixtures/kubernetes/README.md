# Kubernetes fixtures

Objects recorded from `homelab`'s cluster on 13 Dec 2026, trimmed by the owner to the fields the dashboard reads, for
the Kubernetes source's smoke test (`tests/kubernetes_source.rs`). Each file is a JSON array of objects, the `items`
of a list, in the shape the real source lists them:

- `applications.json`: the Argo CD Applications, with `status.sync`, `status.health` and `status.resources`
- `pods.json`: every Pod, with owner references, phase, container statuses and resources
- `owners.json`: ReplicaSets, Deployments, StatefulSets, Jobs and the Sandbox, with their owner references (the real
  source lists only ReplicaSets, Jobs and Sandboxes; the rest are not needed to follow a chain)
- `podmetrics.json`: metrics-server's PodMetrics

## What the recording shows

Nine Applications, all Synced and Healthy: `agent-sandbox`, `agents`, `argocd`, `gvisor`, `homelab-dashboard`,
`padel-booker`, `root` (the app of apps), `storage` and `traefik`.

| App | Pods | How they link |
|---|---|---|
| `agent-sandbox` | 1 | ReplicaSet → Deployment `agent-sandbox-controller` |
| `agents` | 6, in `agents` and `agents-ops` | Sandbox `agent-personal`; Job → CronJob `github-token` (4 Pods); Job `roll-sandboxes` |
| `argocd` | 7 | ReplicaSet → Deployment (6), StatefulSet `argocd-application-controller` |
| `homelab-dashboard` | 1 | ReplicaSet → Deployment `dashboard` |
| `padel-booker` | 1 | ReplicaSet → Deployment `booker` |
| `gvisor`, `root`, `storage`, `traefik` | 0 | |

The 6 Pods in `kube-system` are unowned: k3s itself deploys coredns, local-path-provisioner, metrics-server and
traefik (through a HelmChart, whose install Jobs are the other two). The `traefik` App only lists a HelmChartConfig, so
the traefik Pod is not its own, although a Deployment named `traefik` runs in that namespace.

Sums from `podmetrics.json`:

- `agents`: only `agent-personal` runs; its containers `t3` (14228792n, 465576Ki) and `tailscale` (11180312n,
  68480Ki) make **25409104n = 0.025409104 cores** and **534056 Ki**.
- `argocd`: 3806076n + 477286n + 48288n + 370354n + 11775749n + 908683n + 843162n = **18229598n**.
