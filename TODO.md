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
- [x] Live-verified full pipeline against the real Proxmox box: provision → build → deploy all succeeded (control/Swarm port reachability from outside the lab network not yet confirmed).
- [x] Renamed `Entry` → `Topology` everywhere (DB, API, Rust, UI).

## Phase 7 — Topology & node lifecycle mutability

A deployed Topology is a dead end today: `TopologiesSection.tsx` shows a
`TriggerBuildForm` only until `current_build_id` is first set, then that cell
is just inert text forever — no way to pick a different existing build, no
rename/delete, and node membership is only editable one node at a time from
`NodesSection`'s own dropdown, never from the Topology itself. Node roles
(`runs_server`/`runs_proxy`) are likewise write-once, fixed at `create_node`
time. And unassigning a node that was actually deployed to
(`assign_node_topology` → `db::nodes::assign_topology`) only flips DB state —
it never touches what's still running on the box, so a node moved to another
Topology (or back to the pool) keeps its old nullnet-{server,proxy,client}
services, `.env`, and CA sitting on disk.

- [x] Node role editing after creation: extend node update so `runs_server`/
      `runs_proxy` can flip on an already-created node, not just at
      `create_node` time.
- [x] Enforce exactly one `runs_server` + one `runs_proxy` per Topology at
      assignment/role-edit time (`assign_node_topology`, the new role-edit
      path), not only inside `deploy::run`'s `validate_topology` — closes the
      matching Standing open item below.
- [x] `deploy::teardown_node` (mirrors `deploy_role` in reverse): SSH in and
      `systemctl disable --now nullnet-{server,proxy,client}`, remove the
      `/etc/systemd/system/nullnet-*.service` units and `/root/nullnet`.
      Best-effort/logged, never blocks the caller — the node may already be
      unreachable. Wired into `assign_node_topology` whenever `topology_id`
      actually changes away from a Topology that has ever deployed
      successfully (`deployed_at` set), and into `delete_topology` for every
      node still assigned when a deployed Topology is deleted. `delete_node`
      needs no change here — it already destroys the whole VM via the
      backend, which wipes everything by itself. Not yet live-verified
      against the real Proxmox box (unit-tested/compiled only).
- [x] Topology rename: `PATCH /api/topologies/{id}`.
- [x] Per-Topology config overrides for the port-allowlist/`NET_TYPE` values
      currently hardcoded as constants in `env_template.rs` — new nullable
      columns, `render_server_env` falls back to today's defaults when unset.
      Closes the matching Standing open item below.
- [x] Topology delete: `DELETE /api/topologies/{id}` — refuses while a deploy
      is in flight (same shape as `delete_backend`'s golden-template-job
      guard); its nodes free back to the pool via the existing
      `ON DELETE SET NULL` FK, each first run through the teardown step above.
- [x] Build (re)selection independent of triggering a new build:
      `PATCH /api/topologies/{id}/build` `{build_id}`, sets `current_build_id`
      to any existing **Success** build. `db::topologies::set_current_build`
      already exists (today only called by the build queue worker on its own
      completion) — this just needs an API handler plus a "must be Success"
      check. This is what actually unblocks "deploy a different build":
      `trigger_deploy` already deploys whatever `current_build_id` currently
      points at, it just had no way to be pointed anywhere but the one build
      that happened to finish most recently.
- [x] Wire all of the above into the *current* UI as plain controls (dropdown
      of past successful builds, rename/delete buttons, an "assign
      node"/"remove from topology" control on the Topology row) — just enough
      to exercise the new endpoints by hand. Phase 8 replaces the look of
      this, not the endpoints underneath it.

## Phase 8 — UI redesign

The current UI (`ResourceTable`-driven flat sections stacked on one
`OverviewPage`) was only ever meant to prove the API out, one read-only
column at a time — it was never actually designed. This phase is a
ground-up redesign of the whole thing, and absorbs what was previously
Phase 9 ("Full UI") rather than leaving that as a separate later pass —
there's no reason to build a second flat management UI now just to redesign
it again immediately after.

- [ ] Design pass before implementation — mock the new navigation/page
      structure (e.g. via the `design` skill) rather than iterating in code
      from a blank slate.
- [ ] Per-resource pages instead of one flat dashboard: a Topology gets its
      own page (its nodes, build history/picker, deploy history/log, config)
      instead of everything flattened into stacked overview sections.
- [ ] Full management surface: create/edit/delete backends, nodes,
      Topologies; trigger deploy/redeploy; every Phase 7 mutability action
      (add/remove/reassign a node, edit its roles, rename/delete a Topology,
      reselect its build) gets a real place in the new design, not just the
      bare-bones controls Phase 7 bolted on to prove the endpoints work.
- [ ] Live status wired in once Phase 10 (Status & verification surface, née
      Phase 8) lands: reachability, control-channel TLS handshake state,
      `/api/graph/{stack}`.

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
- [ ] Golden image build/maintenance strategy.
- [ ] Exact semantics of "remove access to a node."
- [ ] Backends beyond Proxmox.
- [ ] Multi-Topology network isolation on a shared backend.
