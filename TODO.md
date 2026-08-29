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
- [x] **Docker images** (2026-08-27): `Dockerfile` (default — bundles the
      full `LocalBuilder` toolchain: git, cargo + nightly/rust-src, protoc,
      node/npm, bpf-linker) and `Dockerfile.lts` (light — just nullnet-lab
      itself, no build toolchain). Verified end-to-end: both serve
      `/api/health` over a mapped port, and the default image's software
      gate actually unlocks once `local` is configured as the builder.
- [ ] CI: build both Docker images (`Dockerfile` and `Dockerfile.lts`) and
      push each, tagged, to the GitHub Container Registry.

## Phase 1 — Core persistence & domain model
- [x] Implement the data model: `Backend`, `Node`, `Topology`, `Secret`, `Build`
      — with migrations. Diesel + bundled SQLite, one shared async
      connection (mirrors nullnet-server's `Db`, no pool), 5 tables with FKs
      + `ON DELETE CASCADE` (verified: deleting a Topology cascades its Nodes).
- [x] Implement per-Topology secret generation and at-rest encryption (own key
      class, mirroring `CERT_ENCRYPTION_KEY` in nullnet-server). `secrets`
      generates fresh JWT/MFA/cert keys per Topology, AES-256-GCM encrypted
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
- [x] **Refactored behind a `Builder` trait** (2026-08-28) so builds aren't
      hardwired to running on this machine: `LocalBuilder` (the above, now
      under `builder/local/`) is the only implementation today, but a future
      remote builder (SSH to a build host, a build farm, ...) is just a new
      struct implementing the same trait in its own submodule. Selection
      moved from an env var to a persisted DB choice the same day — see
      Phase 4's builder-kind picker below.
- [x] **Build queue** (2026-08-30), added once Phase 6 gave `Builder::build`
      a real caller (`POST /api/topologies/{id}/build`): `LocalBuilder` shares
      one mutable git checkout across every build, so two running
      concurrently could genuinely race (one build's `git checkout --force
      --detach` rewriting the tree under another's still-running `cargo
      build`, silently mixing two commits into one artifact). `builder::
      queue` serializes builds through a single persistent worker task —
      this codebase's first (every other job is a one-shot per-request
      spawn) — sized by a new `Builder::max_concurrent_builds()` (default
      `1`, intrinsic to how a builder impl works, not an operator setting).
      No new `BuildStatus` variant needed: `Pending` already meant "queued";
      the queue just makes that window real instead of instantaneous. Also
      completed while touching this path: `builds.log` (every other
      job-tracked entity already had incremental logging, builds didn't),
      and wrapped `LocalBuilder::build`'s blocking git/cargo calls in
      `tokio::task::spawn_blocking` (it was an `async fn` whose entire body
      was synchronous, tying up a tokio worker thread for the whole build).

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
      also cover `git`/`cargo`, and runs at startup, not just before a build
      — reports exactly what's missing and how to install it. Verified for
      real: this dev machine passes the hardware gate (7.4 GB > 6 GB floor)
      but the software gate correctly reports the build capability locked
      (no nightly toolchain, no bpf-linker here), and Nullnet-Lab still
      starts and serves normally — "soft" lock, not a refusal to run.
      *(Originally landed as a shared `capability::software` module;
      corrected below — that check is entirely local-build-specific, never
      a generic Nullnet-Lab concern, so it now lives in
      `builder::local::preflight` instead.)*
- [x] **Surface the result in the UI** (2026-08-27, corrected — previously
      checked off on the mistaken assumption that Phase 4's builder-kind
      picker already covered this; it didn't, the gate was only ever
      `println!`'d to startup logs). Added `GET /api/capability` (live,
      recomputed per request: hardware `Report` + the configured builder's
      `preflight()`, `null` before one is chosen) and a status panel in the
      UI showing both. Verified for real against all three states: no
      builder configured (`software: null`), `local` configured on a machine
      with the full toolchain (`ok: true`), and `local` configured on one
      without it (`ok: false` + the real missing-prerequisite list).
- [x] **Revised 2026-08-28**: the gate is now scaled to the *configured*
      builder rather than one fixed threshold. `Builder` gained
      `hardware_minimums()`/`preflight()`; `LocalBuilder`'s are the numbers
      above, a future remote builder declares its own (no 6 GB RAM needed to
      run a small management server that just dispatches builds elsewhere).
      Before a builder is chosen, a lenient `capability::BASELINE` applies
      instead — first run isn't held to local-build requirements before
      it's even known that's what's wanted.
- [x] **Further refactored** (2026-08-28, same day): `capability::software`
      moved to `builder::local::preflight` and `capability::hardware`
      collapsed into a single `capability.rs` — the "software" half was
      never a generic capability check, only ever `LocalBuilder`'s own
      preflight, so it belongs where the rest of the local-build-specific
      code already lives. `capability` (hardware measurement + `BASELINE`)
      is the only piece that's genuinely builder-agnostic.
- [x] **Reject the pick, not just report it** (2026-08-27): `POST
      /api/builder-config` now runs `capability::check` against the chosen
      builder's own `hardware_minimums()` before persisting, rejecting with
      400 + the real reasons if this machine doesn't meet them. Previously
      only `kind` itself was validated — an underpowered machine could still
      persist "local", and the hard gate wouldn't catch it until the *next*
      restart, by which point Nullnet-Lab refuses to start at all (no way
      back to the UI's "change" control short of editing the database by
      hand). UI's error message now shows the real rejection text instead of
      a bare status code.
- [ ] **Verify on a real resource-constrained VM** that the hardware hard
      gate actually catches an insufficient machine. Tried to reproduce this
      in a memory-limited Docker container (`--memory=300m`) and couldn't:
      `sysinfo` reads `/proc/meminfo`, which Docker doesn't rewrite to
      reflect a cgroup memory limit by default, so the check saw the host's
      real total RAM regardless of the container's cap. Needs a real VM (or
      another way to actually constrain visible RAM) to confirm the gate —
      and the new pick-time rejection above — behave correctly against
      genuinely insufficient hardware, not just low-threshold `evaluate()`
      unit tests against fake `Stats`.

## Phase 4 — Minimal UI
Its first real content ended up being interactive, not read-only: the
operator's one-time builder-kind choice (below) needed a place to be made,
and that's a more useful "first thing to see" than an empty table dump —
the read-only state view (backends/Topologies/builds/nodes) is still coming,
just no longer the opening screen.

- [x] **Builder-kind picker + persistence** (2026-08-28, pulled forward
      alongside the capability-gate revision above — no env var for this,
      per feedback that env vars hurt setup/adoption). New singleton
      `builder_config` DB table (`Db::builder_config()`); `GET`/`POST
      /api/builder-config` (validates against `builder::from_kind` before
      persisting); a real React page — radio choice from the backend's own
      `known_kinds` list (so a future second kind needs no frontend change)
      with a disabled "remote (coming soon)" placeholder, replaced by a
      status line once chosen. Verified end-to-end: fresh start shows no
      builder + baseline gate; choosing "local" via the API persists it;
      restarting re-resolves it from the DB and the gate switches to
      `LocalBuilder`'s real (stricter) thresholds — confirmed against the
      actual served HTML/JS bundle, not just the API.
- [x] **Read-only JSON API + dashboard page** (2026-08-28). `GET
      /api/backends|topologies|builds|nodes`, one per resource (mirrors `db`'s
      per-table file layout) — each returns a `*View` DTO, never the raw DB
      row, so `Backend.credential_enc` in particular can never leak over
      the read-only surface. Handlers moved out of `main.rs` into a proper
      `api` module (`api/{backends,topologies,builds,nodes,builder_config,
      capability,health}.rs` + a shared `to_response` helper), so `main.rs`
      goes back to just startup/wiring. UI restructured the same way — no
      more one god `App.tsx`: `App.tsx` is a composition root over
      `components/{builder,capability,overview}/*`, a generic
      `hooks/useFetch` replaces hand-rolled fetch chains, and a generic
      `ResourceTable` backs all four overview sections instead of four
      near-duplicate tables. Verified for real: `cargo test`/`clippy`/`fmt`
      and `tsc -b`/`eslint`/`vite build` all clean, then the actual release
      binary run live — all four endpoints return `[]` on a fresh DB,
      picking `local` flips `/api/capability` to the real locked-toolchain
      report, and the served JS bundle (fetched back over HTTP, not just
      the build log) contains the new dashboard's real strings ("no
      backends configured yet", "machine capability", the Builds/Topologies/
      Nodes empty-state copy).

## Phase 5 — Backend abstraction + Proxmox adapter
- [x] **`Backend` trait + Proxmox connectivity/status** (2026-08-28).
      Deliberately scoped down from the original plan: node lifecycle
      (create/destroy/deploy/revoke, clone-from-template) is still not
      implemented — no golden VM template exists yet, and that's explicitly
      a later step. This slice only proves a `Backend` row is a real,
      reachable thing. `Backend` trait (`kind`, `status`) in `src/backend/`;
      `ProxmoxBackend` (`src/backend/proxmox/`) authenticates via a
      Proxmox API token (`user@realm!tokenid=secret`, sent as an
      `Authorization: PVEAPIToken=...` header — no ticket/cookie/CSRF flow)
      and reports one of `BackendState::{Online, Offline,
      AuthorizationRejected, Misconfigured, Unreachable, Error}` plus live
      stats (cpu/mem/disk/uptime), not just a bool — each state points at a
      different real-world fix. `Backend.credential_enc` now holds the
      encrypted token; a new `Backend.config` column holds non-secret
      kind-specific settings (Proxmox's node name) as plain JSON, so a
      future backend kind's config never has to be smuggled into the
      encrypted field. `POST /api/backends` (new — pulled forward from
      Phase 9) validates by actually calling `.status()` before persisting,
      same "reject the pick, don't just report it" pattern as the
      builder-config picker; `GET /api/backends` recomputes status live per
      request (same convention as `/api/capability`) rather than trusting a
      stored column. UI: `AddBackendForm` + a status cell (badge + real
      error text) on the existing Backends table. Verified for real against
      a live Proxmox VE 8 box (not mocked) — registering with a real token
      returns `online` with real stats; a revoked token, wrong node name,
      and an unreachable host each correctly reject with 400 and the real
      reason, and none of the three ever got persisted; the served UI
      bundle (fetched over HTTP) contains the new form's real strings. See
      `tests/proxmox-backend-scenarios.md` for the full scenario list and
      open items (TLS verification is unconditionally disabled for this
      self-signed box; no connection/ticket reuse yet; never tried against
      a multi-node cluster).
- [x] **Duplicate-target rejection + delete** (2026-08-28, found by manual
      testing). The user caught two real bugs by hand: (1) the same
      Proxmox box could be registered twice under a different name (a
      trailing-slash `api_url` variant defeated the DB's `name`-only
      uniqueness); (2) a backend registered with an under-privileged token
      showed `online` with silently blank memory/uptime. Both fixed:
      `backend::target_key` gives each kind a canonical "what real thing
      does this point at" identity (for Proxmox: normalized host + node),
      checked against every existing row before persisting — same
      duplicate registration now gets `409` and never gets written;
      `api_url` is also normalized (trailing slash trimmed) before storage.
      Root-caused the blank-stats case for real (not guessed): Proxmox
      silently omits cpu/mem/disk/uptime for a token lacking `Sys.Audit`,
      confirmed by querying the real box with a deliberately unprivileged
      token — `ProxmoxBackend` now surfaces this as a hint on an otherwise
      genuinely-`Online` status instead of an unexplained blank row. Also
      added `DELETE /api/backends/{id}` (per the user's request), refusing
      with `409` while any node still exists on that backend (`ON DELETE
      CASCADE` would otherwise silently take them down too) — verified
      live by inserting a real node row directly and confirming the delete
      is refused, then succeeds once the node is removed. See
      `tests/proxmox-backend-scenarios.md` §3–5.
- [x] **Node lifecycle: create/destroy, start/stop/restart — implemented
      and verified end-to-end** (2026-08-28/29, `phase-5-node-lifecycle`
      branch). Deliberately scoped to VM-level lifecycle only: deploying/running an
      actual nullnet build on a node is Phase 6's job once a node exists,
      not this slice's. `nodes` gained `ssh_public_key`/`ssh_private_key_enc`
      (AES-GCM at rest, same convention as `backends.credential_enc`) and a
      `log`/`error_message` pair mirroring `golden_templates`' own
      step-by-step job reporting. `Backend` gained
      `provision_node`/`destroy_node`/`set_node_power` (start/stop/restart —
      "revoke access" folds into destroy for V1, per README's own open
      question: no separate credential/auth channel to a node exists before
      Phase 6 anyway); `backend::proxmox::node` implements all three purely
      through the REST API, same no-SSH-to-the-host convention as
      `golden_template`. Key design point: unlike the golden-template job
      itself, a cloned node genuinely has `qemu-guest-agent` running (the
      template's own provisioning script installed and enabled it), so
      success is decided by polling `agent/network-get-interfaces` for a
      real IP, not a poweroff-or-timeout guess — a strictly better signal
      than the golden template gets to use. Each node also gets its own
      fresh ed25519 keypair (`ssh-key` crate, not a shelled-out
      `ssh-keygen`) injected via cloud-init's `sshkeys=`, with `ciuser=root`
      pinned explicitly so Phase 6's deploy step has one predictable login
      regardless of what distro a future golden template ends up using.
      `POST/DELETE /api/nodes`, `POST /api/nodes/{id}/power` (start/stop/
      restart) added, following the same background-job/`AbortHandle`-
      registry pattern `api::backends`'s golden-template job already
      established; a minimal `POST /api/topologies` was also added since
      nothing could create one before now, and nodes need somewhere to
      attach. Also refactored `golden_template.rs`'s HTTP plumbing
      (`api_path`/`api_get`/... /`poll_task`/`start_vm`/`stop_vm`/
      `destroy_vm`/`next_vmid`) out into a shared `proxmox::api` module,
      since `node.rs` needed the exact same helpers. UI: minimal
      `AddNodeForm`/`AddTopologyForm`, start/stop/restart buttons, and a
      `NodeStatusCell` showing live status/log/error — `NodesSection`
      polls the whole node list while any row is still pending/
      provisioning (no dedicated per-node status endpoint needed, unlike
      the golden template's, since `list_nodes` already returns everything
      a row needs). Unit-tested (guest-agent response parsing, keypair
      generation, NIC-MAC matching) and **live-verified end-to-end against
      the real box** — create (clone → boot → real DHCP-leased IP,
      independently confirmed via `qm guest exec`/`ip a`, not just the
      app's own report), start/stop/restart, delete-when-running, and
      delete-mid-provisioning-cancellation all exercised for real, plus the
      existing "can't delete a backend with a node on it" guard re-checked
      with an actual node in place. Caught and fixed four more real bugs in
      the process — see `tests/proxmox-backend-scenarios.md` §7 for the
      full list: a stale-`stopped` race in the golden template's own
      `wait_for_poweroff` (pre-existing, only surfaced now because this was
      the first time `provision()` ran again after the earlier refactor),
      a destroy-right-after-stop race needing a short retry, Proxmox's
      `sshkeys` parameter needing *double* percent-encoding, and a cloned
      node's real NIC being indistinguishable from its own `docker0`
      bridge by name alone (fixed by matching on MAC) combined with
      Proxmox's auto-generated cloud-init drive not defaulting to DHCP the
      way the golden template's own hand-built cidata ISO does (fixed by
      setting `ipconfig0=ip=dhcp` explicitly on every clone).
- [x] **Decoupled nodes from Topologies; reworked status and role** (2026-08-29,
      found by the user testing the above — they'd assumed a node could be
      added to a backend without a Topology exising first). `nodes.topology_id`
      is now nullable (`ON DELETE SET NULL`, not `CASCADE` — a node is a
      resource pooled on a backend first, not owned by a Topology, so
      deleting the Topology frees it back to the pool rather than destroying
      it). `NodeStatus` moves from pending/provisioning/running/stopped/
      error/destroyed to **preparing/idle/occupied/offline/error** —
      `idle`/`occupied` are always derived from whether `topology_id` is set
      (`db::enums::active_status_for`), never tracked as an independent
      flag that could drift out of sync with it. `role` (a single
      server|proxy|client value) is replaced by two independent
      `runs_server`/`runs_proxy` flags — never mutually exclusive, a single
      node can genuinely run both at once; every node always also runs
      nullnet-client, which is universal and isn't its own column. Standing
      topology rule, documented but **not yet enforced anywhere** (a
      deliberate choice — blocking it at node-assignment time would fight a
      normal incrementally-built-up topology; the natural place is Phase
      6's actual deploy trigger, once that exists): a Topology needs at
      least one node with `runs_server` and at least one with `runs_proxy`
      among its assigned nodes before it's really deployable.
      Assigning/reassigning a node to a Topology after creation is
      deliberately **not** built yet (per the user, not needed until
      Phase 6's deployment work exists) — for now `topology_id` can only be
      set at node-creation time. Migration rebuilds the whole `nodes` table
      (SQLite can't relax a `NOT NULL`/change a FK's `ON DELETE` action in
      place) with a hand-written data-preserving `INSERT ... SELECT` —
      covered by a real test (`db::tests::
      node_rework_migration_preserves_data_from_the_old_role_and_status_shape`)
      that applies every prior migration, inserts old-shape rows via raw
      SQL, runs this migration, and checks the mapping — not just a
      fresh-DB "does it open" check, which would never have exercised the
      mapping logic at all. That test itself caught a real, wrong assumption
      in its first draft (that a raw connection wouldn't enforce FK
      constraints without an explicit `PRAGMA foreign_keys = ON` — this
      bundled SQLite build does anyway).
- [x] **Golden template automation — implemented and verified end-to-end**
      (2026-08-28). New
      `golden_templates` table (one row per backend: `status` — pending/
      provisioning/ready/failed — `vmid`, an append-only step `log`,
      `error_message`); `api::backends::create_backend` spawns the
      provisioning job in the background right after a backend is added,
      never blocking the add-backend request itself. `GET
      /api/backends/{id}/golden-template` (new) is what the UI polls —
      `GoldenTemplateStatusCell` shows the live status badge, step log, and
      failure reason, `AddBackendForm` gained the static IP/gateway fields
      the job needs (see below).
      `Backend` gained `provision_golden_template(&self, db, template_id)`,
      mirroring `Builder::build`'s "update the DB row as you go" shape.
      `backend::proxmox::golden_template` implements it entirely through
      the Proxmox REST API (no SSH to the Proxmox host needed, so this
      works the same for a real customer's box as it did against the lab's)
      — verified live, piece by piece, against the real box: `download-url`
      fetches the Debian 12 `genericcloud` cloud image (the plain `generic`
      flavor lacks `qemu-guest-agent` — confirmed by mounting it read-only
      with `qemu-nbd`), `import-from` attaches it as the new VM's disk.
      Proxmox's `upload` endpoint only accepts `content=import|iso|vztmpl`
      — no way to upload a custom cloud-init snippet — so instead of
      Proxmox's native cloud-init drive, a hand-built NoCloud `cidata` ISO
      (`user-data`/`meta-data`/`network-config`, built with `genisoimage`,
      now bundled in both Dockerfiles) is uploaded as a plain ISO and
      attached as a second cdrom; cloud-init finds it there the same way.
      The provisioning VM defaults to plain DHCP (same as Proxmox's own
      cloud-init behavior when `ipconfig0` is omitted — confirmed against
      community docs, not assumed); `ProxmoxConfig` gained an optional
      `golden_template: {ip_cidr, gateway, dns?}` override for a backend
      whose network doesn't actually support DHCP (this lab's bridge is one
      such case — see the open issue below). *(Corrected 2026-08-28: this
      was originally a hard-required field with no DHCP fallback at all —
      research into how the wider Proxmox community builds these templates
      turned up that DHCP-by-default is the actual norm, so the mandatory
      static IP was backwards from standard practice and has been loosened
      back to an override.)* Success/failure is determined by one signal (see
      the module's doc comment): the cidata script starts with `set -e` and
      ends with `poweroff`, so a failing step (most likely the network issue
      below) leaves the VM running until the job's own ~20-minute timeout
      force-stops it and reports failure — there's no in-band way to read a
      partial error out of a VM with no SSH key and no guest agent yet.
      Before templating, the one-off cidata drive is detached and replaced
      with a blank Proxmox-managed cloud-init drive (and `ipconfig0`
      cleared) so future clones set their own IP/hostname/key the normal
      way instead of inheriting this job's throwaway address.
      **Network root cause found and fixed (2026-08-28)**: a provisioned
      VM's outbound TCP connections used to hang indefinitely (`0%
      [Connecting to deb.debian.org]`, confirmed live via the QEMU serial
      socket) even with a working static IP/gateway/DNS — this superseded an
      earlier, wrong guess about upstream MAC/client-isolation filtering.
      Real cause: `vmbr0` on the lab box had zero bridge ports.
      NetworkManager was installed alongside Proxmox's usual ifupdown2
      networking with `[ifupdown] managed=true` in `NetworkManager.conf`, so
      it auto-created and activated its own DHCP profile directly on
      `enp3s0` (the bridge's only physical port) — pulling `enp3s0` out of
      `vmbr0` entirely. The Proxmox host still had full internet access only
      because `enp3s0` held its own NM-DHCP'd address directly, bypassing
      the broken bridge — exactly why every *host-side* API call had always
      worked while anything inside a guest VM attached to `vmbr0` had
      nowhere to send a packet. Fixed by unmanaging `enp3s0` in
      NetworkManager (`/etc/NetworkManager/conf.d/99-unmanage-enp3s0.conf`)
      and rebooting the box (an earlier attempt to fix this live via
      `nmcli`/`ifreload -a` knocked the host off the network entirely before
      the bridge could take `enp3s0` back over — a clean reboot avoided that
      race and let ifupdown2 claim it from a cold start instead); confirmed
      after reboot that `brctl show vmbr0` lists `enp3s0` as a real port and
      the host's route table collapsed back to one clean default route.
      **First real end-to-end run, same day, after the network fix**:
      registered a real backend against the live box (no static IP override
      — exercising the new DHCP-default path) and watched
      `golden_templates` go `pending → provisioning → ready` for real, VMID
      102, in about a minute of install time. Independently confirmed
      against the raw Proxmox API afterward (not just our own status
      endpoint): `template: 1`, disk renamed to `local-lvm:base-102-disk-1`
      (Proxmox's own template-conversion naming), `ide2` correctly swapped
      to a blank `local-lvm:vm-102-cloudinit`, no leftover `ipconfig0`. This
      run also caught two real bugs no amount of unit testing or manual
      curl-based testing had exposed, since this was the first time the
      actual shipped Rust code had ever run against a live Proxmox instance
      end-to-end: (1) `backend::proxmox::golden_template`'s HTTP helpers
      built request URLs as `{api_url}{path}` with no `/api2/json` prefix
      (every request 500'd at the very first step) — `status()` in `mod.rs`
      had the prefix right, `golden_template.rs` never did; fixed with a
      shared `api_path()` helper used by all of `api_get`/`api_post`/
      `api_put`/`api_delete`/`api_upload`. (2) confirmed (not a bug, a real
      environment gap) that `genisoimage` must be present on whatever
      machine actually runs the nullnet-lab binary, not the Proxmox host —
      already bundled in both Dockerfiles, just missing from this ad hoc
      dev-machine run until installed for the test.
- [x] **Narrowed the job's required Proxmox permissions** (2026-08-28, found
      immediately after the verified run above by deploying to Docker and
      registering the same box with a deliberately scoped-down token for
      real use). Hit `403 Permission check failed (/storage/local,
      Datastore.Allocate)` at the very first provisioning step: the image
      storage's "import" content type wasn't enabled, and the job used to
      try enabling it itself via `PUT /storage/{storage}` — which needs
      `Datastore.Allocate`, a real storage-*configuration* permission well
      beyond what creating/importing/booting a VM should ever require of a
      token. Fixed: `ensure_import_content` → `check_import_content_enabled`
      now only reads the storage's current content types and fails with a
      one-time manual fix (enable "Import" once in Datacenter → Storage →
      `<storage>` → Edit → Content) instead of silently requesting broader
      access than it needs. See `tests/proxmox-backend-scenarios.md` §6.5.
- [x] **Deleting a backend now cancels its in-flight golden-template job and
      tears down what it built so far — including an already-`ready`
      template** (2026-08-28, verified live end-to-end after two real bugs
      surfaced and got fixed along the way). Previously `DELETE
      /api/backends/{id}` had no idea a background provisioning task even
      existed — it would keep running against a backend with no DB row left
      to report into, and any VM/template it had created on Proxmox would
      be orphaned there with nothing left in nullnet-lab to show it exists
      (the user caught this for real: deleting a backend with a `ready`
      template left the VM sitting on the box). Fixed in three parts:
      `api::backends::GoldenTemplateJobs` tracks each backend's task by its
      `AbortHandle` (registered on spawn, self-removed by the task on
      normal completion) so `delete_backend` can abort a still-running one;
      `Backend::cleanup_golden_template(vmid)` is then called for *any*
      recorded `vmid` regardless of the job's final status — `ready` (a
      real converted template), `provisioning`/`pending` (just aborted), or
      `failed` after a `vmid` was allocated all leave something worth
      destroying, decided purely by "was a vmid ever recorded" (needed
      moving `golden_template::provision`'s `set_vmid` write to right after
      allocation instead of only at success). Wired via axum's `FromRef`
      substate (`api::AppState`) so every other handler's `State<db::Db>`
      stays unchanged.
      **Live-verified against the real box** with a fresh throwaway token
      (created and removed again after) — first attempt still left the VM
      running: Proxmox flatly refuses `qm destroy` on a running VM ("VM is
      running - destroy failed"), which the mid-flight-cancellation case
      always hits (the VM is actively installing packages when cancelled).
      Fixed by stopping the VM first, best-effort, before destroying it.
      Re-tested both real scenarios after that fix: deleting a backend while
      its VM was actively booting/installing → VM confirmed gone from `qm
      list` afterward; deleting a backend with a genuinely `ready` template
      → template confirmed gone too. Neither run touched any of the box's
      other pre-existing VMs.
- [x] **Validated the approach against the wider Proxmox community**
      (2026-08-28) — researched official docs, forum threads, and other
      real projects (`libersoft/proxmox-init`, Terraform's `bpg/proxmox`
      provider) for how people build VMs/templates via the Proxmox API.
      Confirmed independently (not just our own live testing) that: the
      REST API genuinely has no snippet-upload endpoint — `bpg/proxmox`
      itself falls back to SSH/SFTP specifically for snippets and backups
      for this exact reason — so our hand-built NoCloud `cidata` ISO
      uploaded as a plain `content=iso` file is the standard workaround, not
      a one-off hack; `import-from` is the current recommended one-step
      disk-import method (matches ours); and neither Debian's nor Ubuntu's
      cloud images ship `qemu-guest-agent` pre-installed, so switching the
      golden template's base distro would not unlock earlier agent-based
      success detection — the `set -e`/`poweroff`-as-signal design is
      necessary regardless of distro choice. Found and fixed one real gap:
      our code required a static IP/gateway unconditionally, but Proxmox's
      own cloud-init defaults to DHCP whenever `ipconfig0` is omitted — the
      mandatory field was backwards from community norm, so
      `golden_template` is optional again (DHCP unless overridden). Also
      found and guarded against a documented gotcha: Proxmox scans an
      attached cloud-init ISO's filename for the substring "cloudinit" and
      tries to regenerate it on boot, discarding custom data — added a test
      asserting our filename (`nullnet-lab-golden-cidata-<vmid>.iso`) never
      contains that substring, so this stays true on purpose.

## Phase 6 — Topology deployment orchestration
- [x] Assign/reassign an existing node to a Topology (today `topology_id` is only
      set at node-creation time) — the standing item deferred here from
      Phase 5. `PATCH /api/nodes/{id}/topology` (`db::nodes::assign_topology`),
      recomputing the node's status via `active_status_for` only when it's
      currently `Idle`/`Occupied` (a `Preparing`/`Offline`/`Error` node
      stays that way — assignment alone must never make an offline node
      look "occupied and healthy").
- [x] Enforce the topology rule — turned out stricter than originally
      planned: verified against nullnet's own source (`CONTROL_SERVICE_ADDR`/
      `PROXY_IP` are both single values, not lists) that it needs *exactly*
      one `runs_server` node and exactly one `runs_proxy` node (may be the
      same node), not merely "≥1 each". Enforced both as a `409` precheck on
      `POST /api/topologies/{id}/deploy` and again inside `deploy::
      validate_topology` before the job does anything.
- [x] Checked live against nullnet's actual source (not just SETUP.md/
      AGENTS.md prose): `JWT_SIGNING_KEY`/`MFA_ENCRYPTION_KEY`/
      `CERT_ENCRYPTION_KEY` and the port allowlists are read *only* by
      `nullnet-server`'s own code (grepped all three members' `src/`) —
      settles the SETUP.md-vs-Gate-3 discrepancy in SETUP.md's favor; only
      the server's `.env` needs them, allowlists included (nullnet-server
      pushes them to every client/proxy at runtime over gRPC's
      `NetworkType`).
- [x] Generate/template each active role's `.env` per node (a node with both
      `runs_server` and `runs_proxy` set gets both, plus client always;
      `deploy::env_template`) and the default port allowlists for known
      gotchas (SSH `22`, Swarm `2377,7946,4789`) — V1 default, not yet
      operator-configurable.
- [x] Landing a deployable checkout turned out to mean something narrower
      than planned: `setup-*.sh` compiles nullnet *on the node itself*,
      which defeats the entire point of building once via `Builder`
      elsewhere — so `deploy::run` does **not** run those scripts. Instead
      it lands just the binaries + `.service` units at the exact paths
      those units already hardcode (`/root/nullnet/target/release/<name>`,
      `/root/nullnet/members/<name>/.env`) over SSH (`deploy::ssh`, shells
      out to the system `ssh`/`scp` — see `openssh-client` in both
      Dockerfiles), using the per-node keypair Phase 5 already generates.
      Also added, not originally planned: a build-trigger endpoint (`POST
      /api/topologies/{id}/build`) and admin-bootstrap credentials
      (`auth/bootstrap.rs` has no "admin/admin" fallback) — nothing
      previously ever called `Builder::build`/`db.builds().create()`, so
      there was no real build to deploy without this.
- [x] Deploy the server role first, wait for and fetch its self-generated CA
      (`members/nullnet-server/grpc-tls/ca-cert.pem`) — nullnet-lab does not
      generate this CA itself — then push it to every node in the Topology
      (including the server's own, which also always runs client) before
      starting their proxy/client services.
- [x] Start each node's active role service(s) via `systemctl enable --now`;
      record deploy status/log per Topology (`topologies.deploy_status`/
      `deploy_log`/`deploy_error`/`deployed_at`, same job-registry pattern
      as `NodeJobs`/`GoldenTemplateStatus`).
- [x] **Live-verified against the real Proxmox box** (2026-08-29): rebuilt
      and redeployed `nullnet-lab:default`/`:latest` from current `main`
      (the running Docker container had been stale since before Phase
      5/6/the build queue), reusing its existing data volume — migrations
      applied cleanly, the pre-existing `proxmox-lab` backend/`dev-topology`
      Topology carried over. Provisioned a real node (`runs_server` +
      `runs_proxy` both on one node, per the enforced topology) — cloned
      from the golden template, got a real DHCP lease (`10.88.111.62`) —
      then triggered a real build (`git_ref: main`, resolved to
      `e5f6a4f2`), which really cloned nullnet, compiled the full stack
      (`cargo xtask build` + `nullnet-server`/`nullnet-proxy`, ~8.5 minutes,
      confirmed via the container's own compile log) and succeeded. The
      subsequent deploy trigger's log (`topologies.deploy_log`) shows every
      real step completing over actual SSH: topology validated, server
      deployed, its self-generated CA fetched and pushed to the node,
      proxy and client deployed, ending `deploy finished successfully` —
      `deploy_status` landed `success`. Not independently re-confirmed
      beyond the app's own report: a raw TCP check from outside the lab
      network to the node's control (`50051`) and Swarm (`2377`) ports came
      back closed — plausibly a network boundary between this host and the
      lab subnet unrelated to nullnet-lab itself (SSH to the same node on
      `22` worked fine from the same vantage point), but not root-caused
      further, since doing so would mean shelling the real Proxmox API
      token/root password into a command again, which this session already
      chose not to do once before. Worth a closer look before trusting
      Phase 6 for anything beyond "the deploy commands all reported
      success."
- [x] **Renamed `Entry` → `Topology`** (2026-08-30): a build's already
      shareable across more than one `Entry` (the artifact cache is keyed by
      commit/rustc/target, not by which Entry triggered it), so calling the
      thing-you-deploy-to an "Entry" while also calling its nodes+config its
      "topology" was actively confusing — collapsed to one name for both.
      Renamed everywhere: DB table (`entries` → `topologies`, plus
      `nodes.entry_id`/`secrets.entry_id` → `topology_id`, via a new
      migration — SQLite auto-updates the FK definitions on rename, no
      table rebuild needed), API routes (`/api/entries` → `/api/topologies`,
      `/api/nodes/{id}/entry` → `/api/nodes/{id}/topology`), every Rust
      type/fn/module (`EntryView`→`TopologyView`,
      `CreateEntryRequest`→`CreateTopologyRequest`, `db::entries`→
      `db::topologies`, `api::entries`→`api::topologies`, etc.) and the UI
      (`components/entries/`→`components/topologies/`,
      `EntriesSection`→`TopologiesSection`, etc.). `cargo test`/`fmt`/
      `clippy` and `tsc -b`/`eslint`/`vite build` all clean after. Historical
      migration directories/SQL are untouched (renaming an already-applied
      migration's identity would be a real risk to the currently-deployed
      volume) — only a new migration performs the rename, and one existing
      test (`node_rework_migration_preserves_data_from_the_old_role_and_status_shape`)
      deliberately still asserts against the old `entries`/`entry_id` names,
      since it exercises a point in migration history that predates this
      rename.

## Phase 7 — Idempotent redeploy
- [ ] Add convergence logic: redeploying an existing Topology diffs current vs.
      target build/config and applies only the necessary changes/restarts,
      rather than only supporting a first deploy.
- [ ] Post-deploy step for an already-running topology: restart dependent
      containers / `docker service update --force` the Swarm stack (moved
      here from Phase 6 — this is the already-running-workload convergence
      case, not a first deploy).

## Phase 8 — Status & verification surface
- [ ] Add health checks per node/Topology: reachability, control-channel TLS
      handshake result, `/api/graph/{stack}` state — exposed through the API
      so it can back both the UI and (later) automated assertions.

## Phase 9 — Full UI
- [ ] Extend Phase 4's read-only UI into full management: create/edit
      backends/nodes/Topologies, trigger deploy/redeploy, view live status from
      Phase 8.

**— V1 complete —**

## Phase 10 — Topology deployment API (V2)
- [ ] Add a programmatic API to deploy a full topology (a Topology's nodes +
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
- [ ] Multi-Topology network isolation on a shared backend.
- [ ] The `runs_server`/`runs_proxy` data model still technically allows
      *creating* more than one server-flagged or proxy-flagged node per
      Topology (nothing stops it at node-assignment time) — Phase 6 only
      rejects it at the deploy trigger, per nullnet's own single-server/
      single-proxy design. Revisit if that's ever felt as a papercut (e.g.
      surface it earlier, at node-assignment time, instead of only at
      deploy).
- [ ] Phase 6's `.env`/port-allowlist defaults (`deploy::env_template`) are
      hardcoded, not operator-configurable yet — fine for V1's single known
      topology shape, but will need a real settings surface once more than
      one kind of deployment exists.
