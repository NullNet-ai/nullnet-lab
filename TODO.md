# Nullnet-Lab: Development Plan

Chronological build order. Each step is meant to produce something runnable/
testable before moving to the next.

## Phase 0 — Foundations
- [x] Tech stack: axum + rust-embed-served React/TS/Vite UI in one binary.
- [x] Docker images: `Dockerfile` (full build toolchain) and `Dockerfile.lts` (light).
- [x] CI: build both Docker images and push, tagged, to GHCR.

## Phase 1 — Core persistence & domain model
- [x] Data model: `Backend`, `Node`, `Topology`, `Secret`, `Build` + migrations (Diesel/SQLite).
- [x] Per-Topology secret generation, AES-256-GCM at rest under `LAB_ENCRYPTION_KEY`.

## Phase 2 — Build pipeline
- [x] Build runner: fetch git ref, dual-toolchain build via `cargo xtask build`, package artifact.
- [x] Build artifact cache keyed by (commit sha, rustc version, target triple).
- [x] `Builder` trait; `LocalBuilder` is the only impl today.
- [x] Build queue: serializes builds through one persistent worker task; `builds.log`.
- [x] Manual build delete (`DELETE /api/builds/{id}`, row + steps + artifact files) and automatic retention (`NULLNET_MAX_BUILDS`, default 20).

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
- [x] Golden template automation: clone Debian cloud image, hand-built NoCloud cidata ISO, DHCP-by-default with static-IP override; live-verified end-to-end.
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
- [x] Every deploy wipes each node clean first (`deploy::clean_node`), shared with `teardown_node` for a node leaving its Topology — fixes `ETXTBSY` overwriting a binary whose old service was still running.
- [x] Optional `wipe_database` checkbox on deploy additionally clears nullnet-server's own database (`/var/nullnet/data`), which otherwise survives a redeploy.
- [x] Live-verified full pipeline against the real Proxmox box: provision → build → deploy all succeeded.
- [x] Fixed the server's own `.env` never setting `CONTROL_SERVICE_TLS_SAN`, which fell back to a leaf-cert SAN of literal `"localhost"` and failed proxy/client TLS hostname validation.
- [x] `render_server_env` merges mandatory control-plane ports (50051/8080/80/443) into `INGRESS_ALLOW_TCP_PORTS` so an operator's `ingress_tcp_ports` override can't accidentally lock the deployment's own control plane out.
- [x] Admin bootstrap credentials default to `admin`/`admin` (was a random per-topology secret nullnet-lab had no UI to ever show back).
- [x] `deploy::run` normalizes `admin_password` to `admin` on every deploy, not just a `None`-gated backfill, so pre-existing Topologies pick it up too.
- [ ] Let an operator set their own admin username/password per Topology instead of always defaulting to `admin`/`admin`.
- [x] No OS-level firewall on any node — dropped `ufw` entirely, relying solely on `nullnet-client`'s own eBPF firewall (`backend::proxmox::golden_template`'s `USER_DATA` doc comment has the reasoning and accepted tradeoff).
- [ ] **Upstream gap, not fixed here (left for nullnet's own repo):**
      nullnet has no live path from "operator adds a port mapping" to "that
      port is allowed through the eBPF firewall". `nullnet-proxy` reacts
      live to `WatchPortMappings` and opens/closes its own TCP/UDP relay
      listener immediately (`port_mappings.rs`), but that's unrelated to
      `nullnet-client`'s eBPF firewall — `INGRESS_ALLOW_TCP_PORTS`/
      `_UDP_PORTS` come from a separate, one-shot `NetworkType` RPC, read
      from env once via `LazyLock` and applied by `setup_ebpf_firewall`
      exactly once at client startup (`nullnet-client/src/main.rs`); nothing
      calls `ebpf::enable` again or otherwise patches the running firewall's
      allowed ports later, and `nullnet-client` never even references
      `PortMapping` at all. So a relay's listen port silently stays
      unreachable — the proxy will happily bind it, but the client's own
      eBPF firewall on that same node keeps dropping inbound traffic to it
      — until an operator manually adds that port to the Topology's
      `ingress_tcp_ports`/`ingress_udp_ports` override here and redeploys
      (which restarts every node's client with a fresh env). The
      architecturally correct fix belongs in `nullnet`: derive the ingress
      allowlist as a union of the static env config and whatever port
      mappings are currently configured, and push it live (a
      `WatchNetworkType`-style stream, matching the existing `WatchCertificates`/
      `WatchHttpRoutes`/`WatchPortMappings` pattern) so `nullnet-client` can
      patch the running eBPF program's allowed ports the same way
      `Firewall::add`/`remove` already do for VXLAN peers, instead of only
      ever calling `enable()` once. Not something nullnet-lab's own code can
      paper over — noted here as context for whoever picks it up in that
      repo.
- [x] Renamed `Entry` → `Topology` everywhere (DB, API, Rust, UI).
- [x] Pairwise node reachability check (`deploy::reachability`, `POST /api/nodes/check-reachability`) backing the topology-creation wizard's reachability step.

## Phase 7 — Topology & node lifecycle mutability
- [x] Node role editing after creation (`PATCH /api/nodes/{id}/roles`).
- [x] Enforce exactly one `runs_server` + one `runs_proxy` per Topology at assignment/role-edit time, not only inside `deploy::run`.
- [x] Roles belong to the Topology, not the node: created role-less, `assign_topology` resets `runs_server`/`runs_proxy` on move, role editing only appears on Topology-scoped surfaces.
- [x] `deploy::teardown_node`: best-effort SSH cleanup wired into node reassignment and Topology delete. Not yet live-verified against the real Proxmox box.
- [x] Topology rename + per-Topology `NET_TYPE`/port-allowlist config overrides (`PATCH /api/topologies/{id}`).
- [x] Topology delete (`DELETE /api/topologies/{id}`), refusing while a deploy is in flight.
- [x] Build reselection independent of triggering a new build (`PATCH /api/topologies/{id}/build`) — unblocks "deploy a different build".
- [x] Wired all of the above into the *current* UI as plain controls; Phase 8 replaces the look of this, not the endpoints underneath it.

## Phase 8 — UI redesign

The current UI (`ResourceTable`-driven flat sections stacked on one
`OverviewPage`) was only ever meant to prove the API out, one read-only
column at a time — it was never actually designed. This phase is a
ground-up redesign of the whole thing, and absorbs what was previously
Phase 9 ("Full UI") rather than leaving that as a separate later pass —
there's no reason to build a second flat management UI now just to redesign
it again immediately after.

- [x] Design pass before implementation — a clickable HTML mockup (`docs/design/phase-8-ui-mockup.html`), approved before any React code was touched.
- [x] Per-resource pages (Topology/Node/Backend/Build) replace the old flat `OverviewPage`; left-sidebar nav replaces the single scrolling page.
- [x] Full management surface: create/edit/delete backends, nodes, Topologies; trigger deploy/redeploy; every Phase 7 mutability action has a real place in the new design.
- [ ] Live status wired in once Phase 10 (Status & verification surface, née
      Phase 8) lands: reachability, control-channel TLS handshake state,
      `/api/graph/{stack}`.
- [x] Topology creation is a guided wizard (`TopologyWizard`): pick already-provisioned nodes → verify reachability → assign roles (plain/server/proxy/both) → build & deploy.

## Phase 9 — Idempotent redeploy
- [x] Convergence: accepted as already covered by the existing full wipe-and-reinstall every deploy already does, since the DB survives unless `wipe_database` is checked — a real diff/patch is a nice-to-have, not a blocker.
- [x] Post-deploy step nudges dependent Docker workloads on every node (`docker service update --force` any Swarm services, restart any standalone containers) — best-effort, never fails the deploy.

**— V1 complete —**

## Phase 10 — Status & verification surface (V2)
- [ ] Health checks per node/Topology (reachability, control-channel TLS handshake, `/api/graph/{stack}` state) exposed through the API.

## Phase 11 — Topology deployment API (V2)
- [ ] Programmatic API to deploy a full topology in one call and tear it down in one call.
- [ ] Example integration-test harness: deploy → request → assert → tear down.

## Phase 12 — AI assistant (V2)
- [ ] In-UI assistant answering questions about the system, with context over Lab state and docs.

## Phase 13 — Application workload deployment (docker-compose stacks)
- [x] `Stack` data model (`stacks` table): owned by a Topology, pinned to at most one of its currently assigned nodes — same "Topology is durable, Node is disposable" pattern as node roles, so a stack's config survives a node being wiped/reassigned/replaced.
- [x] `deploy::stacks`: pushes a stack's compose file to `/root/nullnet-lab-stacks/{name}/` (deliberately outside `/root/nullnet`, so `clean_node`'s wipe never takes it out) and drives `docker compose up -d` / `pull && up -d` / `down` over the existing SSH transport.
- [x] Every stack name / container name is validated against a strict charset before ever being interpolated into a command string run over SSH as root — the first place in this codebase user-authored data reaches that path.
- [x] `deploy::run`'s per-node loop best-effort reapplies every stack pinned to that node on every redeploy (never `update` — never re-pulls); `teardown_node` best-effort tears a node's pinned stacks down (and unpins them) when it leaves its Topology.
- [x] API: `GET/POST /api/stacks`, `PATCH/DELETE /api/stacks/{id}`, `POST /api/stacks/{id}/apply|update`; `GET /api/nodes/{id}/containers` (live `docker ps -a` query, tags each container `managed` against this node's pinned stacks) and `POST /api/nodes/{id}/containers/{name}/restart`.
- [x] UI: `StacksPanel` on `TopologyDetailPage` (define/pin/apply/update/delete, inline compose editor); first-ever per-node detail page (`NodeDetailPage`, modeled on `BuildDetailPage`) showing live containers with a restart action, linked from `NodesPage`.
- [ ] Live-verified end-to-end against the real Proxmox box — covered so far only by unit tests (`deploy::stacks`, `db::stacks`) and `cargo build`/`clippy`/`fmt`/`tsc`/`eslint`, not a real `docker compose` run on a real node.
- [ ] Multi-node fanout of one stack (today: one nullable `node_id`, one node per stack).
- [ ] Compose-content history/rollback (today: `PATCH` overwrites in place, last-write-wins).
- [ ] Secrets/env-var interpolation for compose content (today: `compose_yaml` stored and pushed verbatim).
- [x] Node service log viewer: `GET /api/nodes/{id}/logs/{service}` — live `journalctl -u {nullnet-server,nullnet-proxy,nullnet-client}` tail, not persisted; `TopologyDetailPage`'s new "Logs" block renders one collapsible, auto-refreshing viewer per node per service actually running there.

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
