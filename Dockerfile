# Default image: nullnet-lab plus everything LocalBuilder needs to actually
# build nullnet on this machine (git, cargo + nightly/rust-src, protoc,
# node/npm, bpf-linker). Use this when the operator picks the "local"
# builder kind. See Dockerfile.lts for a slim image that just runs
# nullnet-lab itself (no build capability — the software gate reports it
# locked, but the server still starts and serves normally).
#
# Versions below (protoc 3.20.3, Node 20.x) match nullnet's own
# setup-server.sh/CI exactly, so a build inside this image behaves the same
# as one on a machine set up by hand.

### --- Stage 1: build the nullnet-lab binary itself --- ###
FROM rust:1-bookworm AS builder

# libsqlite3-sys (bundled) needs a C compiler; the UI is built via build.rs
# shelling out to npm, so Node must be present at compile time too.
RUN apt-get update && apt-get install -y --no-install-recommends \
        pkg-config libssl-dev cmake build-essential ca-certificates curl \
    && curl -fsSL https://deb.nodesource.com/setup_20.x | bash - \
    && apt-get install -y --no-install-recommends nodejs \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY . .
RUN cargo build --release

### --- Stage 2: runtime, with LocalBuilder's full prerequisite set --- ###
FROM debian:bookworm-slim

# genisoimage: builds the NoCloud cidata ISO the golden-template job uploads
# to Proxmox (see backend::proxmox::golden_template) — Proxmox's own upload
# API has no way to accept a cloud-init snippet directly. openssh-client:
# `deploy::ssh` shells out to `ssh`/`scp` to reach a node rather than
# embedding an SSH client library (see src/deploy/ssh.rs).
RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates curl git unzip pkg-config libssl-dev cmake build-essential genisoimage openssh-client \
    && curl -fsSL https://deb.nodesource.com/setup_20.x | bash - \
    && apt-get install -y --no-install-recommends nodejs \
    && curl -OL https://github.com/google/protobuf/releases/download/v3.20.3/protoc-3.20.3-linux-x86_64.zip \
    && unzip -o protoc-3.20.3-linux-x86_64.zip -d protoc3 \
    && mv protoc3/bin/* /usr/local/bin/ \
    && mv protoc3/include/* /usr/local/include/ \
    && rm -rf protoc-3.20.3-linux-x86_64.zip protoc3 \
    && rm -rf /var/lib/apt/lists/*

ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:$PATH

# Stable (default, used to build nullnet-server/nullnet-proxy) + nightly with
# rust-src (needed by ebpf/, per Builder::preflight) + bpf-linker (to link the
# eBPF program) — the exact set `builder::local::preflight::check` looks for.
RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
        | sh -s -- -y --profile minimal --default-toolchain stable \
    && rustup toolchain install nightly --component rust-src \
    && curl -L --proto '=https' --tlsv1.2 -sSf \
        https://raw.githubusercontent.com/cargo-bins/cargo-binstall/main/install-from-binstall-release.sh \
        | bash \
    && cargo binstall -y bpf-linker

COPY --from=builder /app/target/release/nullnet-lab /usr/local/bin/nullnet-lab

# LAB_ENCRYPTION_KEY has no default — the operator must supply it (see
# README.md). DATABASE_URL/NULLNET_WORKSPACE_DIR/NULLNET_ARTIFACTS_DIR are
# pointed at one persisted volume so a build's checkout/artifact cache
# survives a container restart.
ENV DATABASE_URL=/data/nullnet-lab.db \
    NULLNET_WORKSPACE_DIR=/data/workspace/nullnet \
    NULLNET_ARTIFACTS_DIR=/data/artifacts
WORKDIR /data
VOLUME ["/data"]

EXPOSE 8085
ENTRYPOINT ["nullnet-lab"]
