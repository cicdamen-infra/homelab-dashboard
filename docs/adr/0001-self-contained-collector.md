# Self-contained collector instead of a Prometheus stack

The dashboard collects its own readings: it reads the host's `/proc` and `/sys` directly, asks the Kubernetes API (metrics-server, Argo CD Applications) for per-App data, and keeps its own history in SQLite. We chose this over Prometheus + node-exporter + kube-state-metrics with a Rust frontend because the homelab is a single 11 GiB Intel N97, where that stack would cost 0.5–1 GiB of memory, and because writing the collection in Rust is a point of the project rather than a chore to outsource.

## Consequences

History, downsampling and graphs are ours to build and maintain. If alerting or many more Machines arrive later, revisit this: Prometheus becomes the cheaper path once we would otherwise be re-implementing its storage and query engine.
