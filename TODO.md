# Nullnet-Lab: Development Plan

Chronological build order. Each step is meant to produce something runnable/
testable before moving to the next.

## Phase 0 — Foundations
- [x] Tech stack: axum + rust-embed-served React/TS/Vite UI in one binary.
- [x] Docker images: `Dockerfile` (full build toolchain) and `Dockerfile.lts` (light).
- [ ] CI: build both Docker images and push, tagged, to GHCR.

## Phase 1 — Core persistence & domain model
- [x] Data model: `Backend`, `Node`, `Topology`, `Secret`, `Build` + migrations (Diesel/SQLite).
- [x] Per-Topology secret generation, AES-256-GCM at rest under `LAB_ENCRYPTION_KEY`.

## Phase 2 — Build pipeline
- [x] Build runner: fetch git ref, dual-toolchain build via `cargo xtask build`, package artifact.
- [x] Build artifact cache keyed by (commit sha, rustc version, target triple).
- [x] `Builder` trait; `LocalBuilder` is the only impl today.
- [x] Build queue: serializes builds through one persistent worker task; `builds.log`.
- [x] Manual build delete (`DELETE /api/builds/{id}`, row + steps + artifact
      files, refusing an active or in-use build) and automatic retention
      (`NULLNET_MAX_BUILDS`, default 20 — oldest builds pruned after each
      new one finishes, skipping active/in-use ones).

## Phase 3 — Machine capability gate
- [x] Hard gate: RAM/disk/CPU check, floor set from a real successful build (6 GB RAM).
- [x] Soft gate: prerequisite check (protoc, nightly+rust-src, bpf-linker, node/npm, git/cargo).
- [x] Surfaced in UI: `GET /api/capability`, live per request.
- [x] Gate scaled to the configured builder (`hardware_minimums()`/`preflight()` per `Builder`).
- [x] `capability::software` moved into `builder::local::preflight` (it was never generic).
- [x] `POST /api/builder-config` rejects an unfit pick (400 + reasons), not just reports it later.
- [ ] Verify the hard gate on a real resource-constrained VM (Docker `--memory` cap didn't work — `sysinfo` reads host `/proc/meminfo`, unaffected by cgroup limits).

## Phase 4 — Minimal UI
- [x] Builder-kind picker + persistence (`builder_config` table, `GET`/`POST /api/builder-config`).
- [x] Read-only JSON API + dashboard (`GET /api/backends|topologies|builds|nodes`, `*View` DTOs).

## Phase 5 — Backend abstraction + Proxmox adapter
- [x] `Backend` trait + Proxmox connectivity/status (API token auth, live stats, `POST /api/backends` validates before persisting).
- [x] Duplicate-target rejection (`backend::target_key`) + `DELETE /api/backends/{id}` (blocked while nodes exist).
- [x] Node lifecycle (create/destroy/start/stop/restart) via Proxmox REST API only, cloud-init + per-node ed25519 keypair; live-verified end-to-end on the real box.
- [x] Decoupled nodes from Topologies (`topology_id` nullable, `SET NULL`); status reworked to preparing/idle/occupied/offline/error; `role` replaced by independent `runs_server`/`runs_proxy` flags.
- [x] Golden template automation: clone Debian cloud image, hand-built NoCloud cidata ISO, DHCP-by-default with static-IP override; live-verified end-to-end (root-caused a host bridge/NetworkManager networking bug along the way).
- [x] Narrowed required Proxmox token permissions (no `Datastore.Allocate` needed).
- [x] Deleting a backend cancels its in-flight golden-template job and tears down what it built, including an already-`ready` template.
- [x] Validated the whole approach against wider Proxmox community practice (docs, forums, `bpg/proxmox`).

## Phase 6 — Topology deployment orchestration
- [x] Assign/reassign an existing node to a Topology (`PATCH /api/nodes/{id}/topology`).
- [x] Enforce exactly one `runs_server` + one `runs_proxy` node per Topology (may be the same node), checked pre-deploy and inside the job.
- [x] Confirmed against nullnet's source: env keys/port allowlists are server-only config.
- [x] Generate per-node `.env` (server/proxy/client) + default port allowlists.
- [x] `deploy::run` lands prebuilt binaries + `.service` units over SSH (no on-node compile); added build-trigger endpoint and admin-bootstrap credentials.
- [x] Deploy server first, fetch its self-generated CA, push to every node before starting proxy/client.
- [x] Start each node's services via `systemctl enable --now`; deploy status/log tracked per Topology.
- [x] Every deploy wipes each node clean first (`deploy::clean_node`: stop/
      disable every nullnet-{server,proxy,client} unit, remove the unit
      files, `rm -rf /root/nullnet`) instead of layering onto whatever an
      earlier attempt (or a since-changed role) left behind — fixes
      `scp: dest open ...: Failure` (`ETXTBSY`) overwriting a binary whose
      old service was still running. Shares its cleanup command with
      `teardown_node`, which uses the same wipe when a node leaves its
      Topology instead.
- [x] Optional "wipe database" on deploy (`POST /api/topologies/{id}/deploy`
      `{ wipe_database: bool }`, a checkbox on `DeployTopologyButton`,
      default unchecked/preserve) — nullnet-server's own database
      (`/var/nullnet/data`) sits outside the binary/service wipe every
      deploy already does, so it survives a redeploy unless this is
      explicitly checked for a genuinely from-scratch deploy.
- [x] Live-verified full pipeline against the real Proxmox box: provision → build → deploy all succeeded (control/Swarm port reachability from outside the lab network not yet confirmed).
- [x] Renamed `Entry` → `Topology` everywhere (DB, API, Rust, UI).
- [x] Pairwise node reachability check (`deploy::reachability`, `POST
      /api/nodes/check-reachability`) — SSHes into each candidate node and
      probes a raw TCP connection to every other one's IP on port 22, since
      a node being individually up says nothing about whether the group can
      actually reach each other (a backend firewall rule, wrong VLAN, ...).
      Backs the topology-creation wizard's reachability step (Phase 8).

## Phase 7 — Topology & node lifecycle mutability
- [x] Node role editing after creation (`PATCH /api/nodes/{id}/roles`).
- [x] Enforce exactly one `runs_server` + one `runs_proxy` per Topology at
      assignment/role-edit time, not only inside `deploy::run`.
- [x] Roles belong to the Topology, not the node: a node is created role-
      less (no more role picker in `AddNodeForm`/`CreateNodeRequest`),
      `assign_topology` resets `runs_server`/`runs_proxy` back to `false`
      the moment a node actually moves to a different Topology (or the
      pool) so a role never silently carries over, and `set_node_roles`
      now refuses (`409`) on a node with no Topology at all. Role editing
      only appears on Topology-scoped surfaces (`TopologyNodesPanel`, the
      wizard's role step) — the plain Nodes tab shows it read-only.
- [x] `deploy::teardown_node`: best-effort SSH cleanup (stop services, remove
      unit files, wipe `/root/nullnet`), wired into node reassignment and
      Topology delete. Not yet live-verified against the real Proxmox box.
- [x] Topology rename + per-Topology `NET_TYPE`/port-allowlist config
      overrides (`PATCH /api/topologies/{id}`).
- [x] Topology delete (`DELETE /api/topologies/{id}`), refusing while a
      deploy is in flight.
- [x] Build reselection independent of triggering a new build
      (`PATCH /api/topologies/{id}/build`) — unblocks "deploy a different
      build".
- [x] Wired all of the above into the *current* UI as plain controls; Phase 8
      replaces the look of this, not the endpoints underneath it.

## Phase 8 — UI redesign

The current UI (`ResourceTable`-driven flat sections stacked on one
`OverviewPage`) was only ever meant to prove the API out, one read-only
column at a time — it was never actually designed. This phase is a
ground-up redesign of the whole thing, and absorbs what was previously
Phase 9 ("Full UI") rather than leaving that as a separate later pass —
there's no reason to build a second flat management UI now just to redesign
it again immediately after.

- [x] Design pass before implementation — a clickable HTML mockup
      (`docs/design/phase-8-ui-mockup.html`) of the new nav/page structure,
      approved before any React code was touched.
- [x] Per-resource pages instead of one flat dashboard: a Topology gets its
      own page (`TopologyDetailPage` — nodes, build picker/trigger, config
      overrides, deploy log) instead of everything flattened into stacked
      overview sections. Left-sidebar nav (Topologies/Nodes/Backends/
      Builds/Settings) replaces the single scrolling page; Topologies is a
      status-carrying card grid instead of a table.
- [x] Full management surface: create/edit/delete backends, nodes,
      Topologies; trigger deploy/redeploy; every Phase 7 mutability action
      (add/remove/reassign a node, edit its roles, rename/delete a Topology,
      reselect its build) has a real place in the new design.
- [ ] Live status wired in once Phase 10 (Status & verification surface, née
      Phase 8) lands: reachability, control-channel TLS handshake state,
      `/api/graph/{stack}`.
- [x] Topology creation is a guided wizard (`TopologyWizard`, replacing the
      old bare name-only `AddTopologyForm`): pick already-provisioned nodes
      → verify they can reach each other → assign roles (plain/server/
      proxy/both) → build & deploy — same underlying endpoints as
      `TopologyDetailPage`, just walked in the order each step actually
      depends on the last.

## Phase 9 — Idempotent redeploy
- [ ] Convergence logic: redeploying an existing Topology diffs current vs. target build/config, applies only necessary changes/restarts.
- [ ] Post-deploy step for an already-running topology: restart dependent containers / `docker service update --force`.

## Phase 10 — Status & verification surface
- [ ] Health checks per node/Topology (reachability, control-channel TLS handshake, `/api/graph/{stack}` state) exposed through the API.

**— V1 complete —**

## Phase 11 — Topology deployment API (V2)
- [ ] Programmatic API to deploy a full topology in one call and tear it down in one call.
- [ ] Example integration-test harness: deploy → request → assert → tear down.

## Phase 12 — AI assistant (V2)
- [ ] In-UI assistant answering questions about the system, with context over Lab state and docs.

## Standing open items
- [ ] Rustup Docker-overlay `EXDEV` failure: `ebpf/rust-toolchain.toml` (in
      the `nullnet` repo) pins a floating `channel = "nightly"`, so rustup
      may try to auto-sync it to a newer nightly on any `cargo xtask build`
      invocation; the update's rename can straddle the image's read-only
      overlay2 layer and the container's writable layer, which the kernel
      refuses (`Invalid cross-device link (os error 18)`), failing the
      build outright. Currently mitigated by `run_cargo_with_retry` in
      `builder/local/mod.rs` (detect the failure, reinstall the `nightly`
      toolchain fresh, retry the cargo call once) — **this is a temporary
      duct-tape fix**, not the real one, kept only because nothing better
      was ready. Real fix, containable to this repo (no `nullnet` changes
      needed): point `RUSTUP_HOME` at the persisted `/data` volume instead
      of the image's baked-in layer, and install/update the toolchain
      there at container first-boot rather than at `docker build` time —
      then every rustup file (toolchains + its own rename tmp dir) lives
      on one real filesystem, so the rename can never cross a layer
      boundary. Moderate effort (Dockerfile/entrypoint rework); once done,
      remove `run_cargo_with_retry`/`is_stale_nightly_toolchain_rename_
      failure`/`repair_nightly_toolchain` and go back to plain `run_cargo`.
- [ ] Golden image build/maintenance strategy.
- [ ] Exact semantics of "remove access to a node."
- [ ] Backends beyond Proxmox.
- [ ] Multi-Topology network isolation on a shared backend.

### UI
- [ ] `TopologyNodesPanel`'s "+ add node…" selector silently disappears once every node system-wide has a `topology_id` (the unassigned pool is empty) — correct behavior, but gives no explanation. Show an empty-state message instead of just hiding the control.
