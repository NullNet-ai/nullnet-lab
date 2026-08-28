# Nullnet-Lab: Development Plan

Chronological build order. Each step is meant to produce something runnable/
testable before moving to the next — later steps depend on the data model and
build pipeline landing first, since almost everything else templates off them.

**Adjusted 2026-08-28**: pulled a minimal UI forward (ahead of the Backend
abstraction work) so there's something to look at sooner, and added a new
machine capability gate — see Phase 3/4 below.

## Phase 0 — Foundations
- [x] Finalize tech stack decision (orchestrator language/framework, DB) and
      scaffold the project (repo layout, CI, lint/test baseline). Matches
      nullnet-server: axum + rust-embed-served React/TS/Vite UI (+ Tailwind)
      in one binary, `build.rs` builds the UI as part of `cargo build`.
      Diesel + SQLite deferred to Phase 1, where the data model lands.

## Phase 1 — Core persistence & domain model
- [x] Implement the data model: `Backend`, `Node`, `Entry`, `Secret`, `Build`
      — with migrations. Diesel + bundled SQLite, one shared async
      connection (mirrors nullnet-server's `Db`, no pool), 5 tables with FKs
      + `ON DELETE CASCADE` (verified: deleting an Entry cascades its Nodes).
- [x] Implement per-Entry secret generation and at-rest encryption (own key
      class, mirroring `CERT_ENCRYPTION_KEY` in nullnet-server). `secrets`
      generates fresh JWT/MFA/cert keys per Entry, AES-256-GCM encrypted
      under `LAB_ENCRYPTION_KEY`; verified the stored ciphertext never
      contains the plaintext and round-trips back through decryption.

## Phase 2 — Build pipeline
- [x] Implement the build runner: fetch a git ref (branch/tag/commit), run
      the dual-toolchain build (stable workspace + nightly `ebpf/`) via
      `cargo xtask build`, and package the resulting binaries + resources as
      a build artifact. Reuses nullnet's own CI/setup-script commands
      verbatim (`cargo xtask build --release`, `cargo build -p nullnet-server
      --release`, `-p nullnet-proxy --release`) rather than reimplementing
      any build step; a preflight check (protoc, nightly+rust-src,
      bpf-linker, node/npm) fails fast with what's missing before cloning or
      compiling anything.
- [x] Build artifact cache keyed by `(commit sha, rustc version, target
      triple)` — implemented rather than deferred, since it directly serves
      the project's own reason for existing (fast re-deployment).

## Phase 3 — Machine capability gate
Since builds run on this machine for now (no remote build workers yet), the
system should check whether it's actually fit to do that *before* anything
else runs, not fail confusingly partway through a build.

- [x] **Hard gate — resource check.** Collects RAM, free disk space (for the
      filesystem that actually contains the workspace, not just whichever
      mounted disk has the most free space), and CPU core count; refuses to
      start below sane minimums. RAM floor is set from a real data point,
      not a guess: Phase 2's real build (nullnet-server + nullnet-proxy,
      release, LTO on) completed successfully on this machine's actual
      7.4 GB, so the floor is 6 GB, not a higher guessed number that would
      have rejected a machine already proven capable.
- [x] **Soft gate — prerequisite check.** Broadened Phase 2's build-time-only
      preflight check (protoc, nightly+rust-src, bpf-linker, node/npm) to
      also cover `git`/`cargo`, moved to a shared `capability::software`
      module the build runner now calls too (no duplicated logic), and runs
      at startup, not just before a build — reports exactly what's missing
      and how to install it. Verified for real: this dev machine passes the
      hardware gate (7.4 GB > 6 GB floor) but the software gate correctly
      reports the build capability locked (no nightly toolchain, no
      bpf-linker here), and Nullnet-Lab still starts and serves normally —
      "soft" lock, not a refusal to run.
- [ ] Surface the result in the UI (Phase 4) — printed at startup for now.

## Phase 4 — Minimal UI
A read-only window into what Nullnet-Lab already knows, ahead of the
Backend/Proxmox abstraction work — replaces the placeholder health-check
page with real data before adding any management actions.

- [ ] A small read-only JSON API over what already exists: backends,
      Entries, builds, nodes (empty lists are fine — there's no Proxmox
      adapter yet to populate them) and the Phase 3 capability-gate result.
- [ ] A real page (React + Tailwind) rendering that — no create/edit/deploy
      actions yet, those need Phase 5+ underneath them first.

## Phase 5 — Backend abstraction + Proxmox adapter
- [ ] Define the `Backend` trait: create/destroy node, deploy artifact to
      node, lifecycle control, revoke node access.
- [ ] Implement the Proxmox adapter against a manually-prepared placeholder
      VM template (golden-image automation itself is an open question, not
      scheduled — see README.md) — clone, boot, cloud-init IP/hostname/SSH
      key injection.

## Phase 6 — Entry deployment orchestration
- [ ] Generate/template each node's `.env` (role-specific: server / proxy /
      client) and the Entry's CA, including sane default port allowlists for
      known gotchas (e.g. Swarm's `2377,7946,4789`).
- [ ] Push the build artifact + config + CA to each node, start the
      corresponding service, and run the post-deploy step (restart dependent
      containers / `docker service update --force` the Swarm stack).

## Phase 7 — Idempotent redeploy
- [ ] Add convergence logic: redeploying an existing Entry diffs current vs.
      target build/config and applies only the necessary changes/restarts,
      rather than only supporting a first deploy.

## Phase 8 — Status & verification surface
- [ ] Add health checks per node/Entry: reachability, control-channel TLS
      handshake result, `/api/graph/{stack}` state — exposed through the API
      so it can back both the UI and (later) automated assertions.

## Phase 9 — Full UI
- [ ] Extend Phase 4's read-only UI into full management: create/edit
      backends/nodes/Entries, trigger deploy/redeploy, view live status from
      Phase 8.

**— V1 complete —**

## Phase 10 — Topology deployment API (V2)
- [ ] Add a programmatic API to deploy a full topology (an Entry's nodes +
      config) in one call and tear it down in one call, built for automated
      callers.
- [ ] Provide an example integration-test harness against it: deploy a
      topology → issue a predefined request → assert the expected result →
      tear down.

## Phase 11 — AI assistant (V2)
- [ ] Add an in-UI assistant that can answer questions about the system and
      help navigate setup/management, with context over the Lab's own state
      and documentation.

## Standing open items (not phased — revisit when they become blocking)
- [ ] Golden image build/maintenance strategy.
- [ ] Exact semantics of "remove access to a node."
- [ ] Backends beyond Proxmox.
- [ ] Multi-Entry network isolation on a shared backend.
