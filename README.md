# Nullnet-Lab: Project Overview

## Why this exists

Every change to nullnet must be verified end-to-end on a real, multi-node Linux
deployment before it can ship (see `nullnet/AGENTS.md`, Gate 3). Today that
verification is entirely manual: rebuild each binary, copy `.env` files and
`ca-cert.pem` by hand, restart the right systemd units, remember to
`docker service update --force` the Swarm stack, remember to allowlist
`2377,7946,4789` or the worker goes `Down`. It's slow, error-prone, and it
discourages testing multi-node topologies precisely when they matter most.

**Nullnet-Lab** automates all of that: build, deploy, configure, and tear down
a nullnet topology on demand, on infrastructure the team already uses.

## What it is

A locally-run (single service, can run in Docker) system that:
- Talks to infrastructure backends (Proxmox first) to create/destroy nodes and
  run software on them.
- Builds nullnet from any git ref (branch, tag, or commit), including the
  dual-toolchain build (stable workspace + nightly `ebpf/`).
- Remembers backends, nodes, and **Entries** (a named set of nodes running a
  specific nullnet build, wired together as a working deployment) across
  sessions.
- Provides a UI to drive all of the above.

## Core concepts

- **Backend** — an infrastructure provider capable of hosting nodes (e.g. a
  Proxmox cluster). Nullnet-Lab talks to it through a common interface so more
  backends can be added later without changing the rest of the system.
- **Node** — a single VM (or, later, other compute unit) provisioned on a
  backend, capable of running Docker containers. Every node always runs
  nullnet-client; it can independently also run the server and/or proxy role
  (not mutually exclusive — a single node can run both). A node is a resource
  pooled on its backend first — it doesn't need an Entry to exist, and is
  only `occupied` once actually assigned to one.
- **Entry** — a named, persisted nullnet deployment: a specific build, a
  specific set of nodes (needing at least one `server` node and at least one
  `proxy` node among them to be a complete topology), and its own generated
  secrets (`JWT_SIGNING_KEY`,
  `MFA_ENCRYPTION_KEY`, `CERT_ENCRYPTION_KEY`, CA cert/key) — never shared
  across Entries, mirroring how SETUP.md treats these key classes today.

## Feature list

### V1

- **Backend integration (Proxmox)**
  - Node creation / teardown
  - Deploying built software onto a node
  - Managing a node's software lifecycle (start/stop/restart the nullnet
    service; restart dependent Docker containers / `docker service update
    --force` a Swarm stack after a nullnet restart, per AGENTS.md Gate 3)
  - Nodes run Docker containers
  - Revoking/removing a node's access (decommission a node and invalidate its
    credentials — exact scope to be nailed down, see "Open questions" below)
- **Building nullnet** — dual-toolchain build (stable + nightly, via
  `cargo xtask build`) from a chosen git branch/tag/commit, producing binaries
  + all necessary resources.
  - *Optional:* build artifact cache keyed by `(commit sha, rustc version,
    target triple)`.
  - Runs behind a `Builder` trait, not hardwired to this machine: today's
    only implementation builds locally, but a future remote builder (a build
    farm, an SSH'd-to host) is a new implementation of the same trait. Which
    one is active is a one-time choice made through the UI and persisted in
    the database — not an env var, so there's nothing extra to configure to
    get started.
- **Machine capability gate** — a hard resource check (RAM, disk space, CPU
  cores) refuses outright on a host too small for the *configured* builder,
  and a separate soft check reports exactly which prerequisites that builder
  needs (for the local builder: `git`, `cargo`, `protoc`, a `nightly`
  toolchain with `rust-src`, `bpf-linker`, `node`/`npm`) and how to install
  them. Both run at startup. Before a builder is chosen, only a lenient
  baseline applies — enough to run Nullnet-Lab's own small server, not to
  compile nullnet — so first run isn't blocked before the operator has even
  picked one.
- **Persistent state** — backends, nodes, and Entries survive restarts; an
  Entry's own secrets/CA are generated once and persisted with it.
- **Entry deployment** — generate/template each node's `.env`, land a
  deployable checkout and the built binaries on each node, deploy the
  server first and fetch its self-generated CA, then push that CA and start
  the remaining nodes' services.
- **Idempotent redeploy** — redeploying an existing Entry converges it to the
  target build/config (restarting only what actually changed) instead of only
  supporting a first-time deploy.
- **Status surface** — node reachability, control-channel TLS handshake state,
  and `/api/graph/{stack}` are surfaced back through the API/UI — this is the
  same evidence AGENTS.md Gate 3 asks a human to collect manually today.
- **UI** — React + Tailwind. Ships incrementally: its first real screen is
  the one-time builder-kind picker above, ahead of the Backend/Proxmox
  abstraction work; a read-only view of current state
  (backends/Entries/builds/nodes) comes next, then management
  actions (create/edit, trigger deploy/redeploy, live status) come once
  there's something underneath them to act on.

### V2

- **AI assistant** — answers questions about the system and helps navigate
  setup/management from within the UI.
- **Topology deployment API** — a programmatic API to stand up a full
  topology (an Entry's nodes + config) in one call and tear it down in one
  call, built for automated use rather than the interactive UI flow. Intended
  use case: an integration test deploys a topology, fires a predefined
  request through it, asserts the expected result, then tears the topology
  down — making Nullnet-Lab usable as a CI primitive, not just a dev tool.

### Open questions (to discuss later, not scheduled into V1 or V2)

- **Golden image maintenance** — how the base VM template (OS, kernel
  version, Docker, prerequisite packages) is built and kept current as
  nullnet's own requirements move (e.g. the TCX attach kernel floor).
- Exact semantics of "remove access to a node" (decommission vs. credential
  revocation vs. both).
- Support for backends beyond Proxmox.
- Network/bridge isolation strategy for running multiple Entries
  concurrently on one backend without net-id/IP collisions.

## Running locally

Two env vars matter today:

```
LAB_ENCRYPTION_KEY=<32 raw bytes or 64 hex chars>   # required — refuses to start without it
DATABASE_URL=nullnet-lab.db                         # optional, defaults to ./nullnet-lab.db
```

`LAB_ENCRYPTION_KEY` encrypts Entry secrets (and backend credentials) at
rest — generate one with `openssl rand -hex 32`, and keep it stable, since
rotating it makes existing encrypted rows undecryptable. It's a key class of
its own, never shared with anything nullnet-server encrypts. `cargo run`
opens/migrates the SQLite database (bundled, no system SQLite needed) and
serves the UI + API on `http://127.0.0.1:8085`.

Building nullnet itself (the build runner) reads three more, all optional:

```
NULLNET_REPO_URL=https://github.com/NullNet-ai/nullnet.git   # default shown
NULLNET_WORKSPACE_DIR=workspace/nullnet                       # default shown
NULLNET_ARTIFACTS_DIR=artifacts                                # default shown
```

A build clones/fetches `NULLNET_REPO_URL` into `NULLNET_WORKSPACE_DIR` (one
shared checkout, reused and re-checked-out per build — untracked files like
`target/` are left alone between builds, so incremental compilation carries
over), resolves the requested branch/tag/commit, and runs the same commands
nullnet's own CI/setup scripts do: `cargo xtask build --release` (client +
ebpf) then `cargo build -p nullnet-server --release` and `-p nullnet-proxy
--release`. A build needing `protoc`, a `nightly` toolchain with `rust-src`,
`bpf-linker`, or `node`/`npm` and not finding one fails fast with exactly
what's missing, before spending any time cloning or compiling. A prior
successful build for the same `(commit, rustc version, target triple)` is
reused from `NULLNET_ARTIFACTS_DIR` instead of rebuilding.

## Tech stack (starting point, open to revision)

- Backend/orchestrator: to be finalized — lightweight and flexible; a Rust
  service (matching the rest of the codebase's idioms — `axum`, `diesel`,
  SQLite) is the leading candidate.
- UI: React + Tailwind.
- First backend integration: Proxmox (entire dev team already uses it).
- V1 runs locally, optionally in Docker, so it can run on a developer's own
  setup.
