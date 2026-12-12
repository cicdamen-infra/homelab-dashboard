# syntax=docker/dockerfile:1

# Builds the dashboard into a small linux/amd64 image. CI publishes it on every push to main
# (.github/workflows/publish.yml); homelab-k3s runs it (see README.md for what the Pod needs).

# Keep in step with the Rust version in mise.toml.
FROM rust:1.100.1-slim-trixie AS build
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked --bin homelab-dashboard \
    && cp target/release/homelab-dashboard /usr/local/bin/

# glibc and libgcc only, no shell. Runs as root on purpose: ADR-0002 gives the collector root to read
# host /proc and /sys (RAPL's energy counter is root-only).
FROM gcr.io/distroless/cc-debian13
COPY --from=build /usr/local/bin/homelab-dashboard /usr/local/bin/homelab-dashboard
# The binary's defaults (src/main.rs) fit the image: it serves on 8080 and keeps history in /data/dashboard.sqlite.
EXPOSE 8080
# Declared so /data exists even when nothing is mounted there; the store does not create it.
VOLUME /data
ENTRYPOINT ["/usr/local/bin/homelab-dashboard"]
