# Test scenarios: Proxmox backend registration & status

Manual/exploratory test scenarios for the `Backend` trait's first slice
(`src/backend/`, `src/backend/proxmox/`) and `POST`/`GET /api/backends`.
Node lifecycle (create/destroy/deploy/revoke a VM) isn't implemented yet —
this phase only proves a `Backend` row is a real, reachable thing. Scenarios
in §1–§2 were run for real against a live Proxmox VE 8 box
(`10.88.111.10:8006`, single node `proxmox`) on 2026-08-28, not simulated;
§3 lists what's still open.

Related code: `src/backend/mod.rs`, `src/backend/proxmox/mod.rs`,
`src/api/backends.rs`, `ui/src/components/backends/AddBackendForm.tsx`,
`ui/src/components/overview/BackendsSection.tsx`.

## 1. Registration (`POST /api/backends`)

- **1.1 Valid token + correct node → 201, persists, reports `online`.**
  Real token (`root@pam!nullnetlab=...`, generated via Proxmox's own
  `access/users/.../token/...` endpoint), correct `api_url`/`node`. Got
  `201` with `status.state == "online"` and real stats (`mem_total_bytes`,
  `uptime_secs`, ...). A following `GET /api/backends` shows the same row
  with freshly-recomputed (not stale) stats.
- **1.2 Bad/revoked token → 400, does not persist.** Same request with the
  token's secret zeroed out. Got `400` with body `backend did not come back
  online: HTTP 401 Unauthorized: token rejected`
  (`BackendState::AuthorizationRejected`). Confirmed via a following `GET
  /api/backends` that nothing new was written.
- **1.3 Correct token, wrong node name → 400, does not persist.** `config:
  {"node": "does-not-exist"}`. Got `400`: `backend did not come back
  online: node 'does-not-exist' not found on this Proxmox instance`
  (`BackendState::Misconfigured`).
- **1.4 Unreachable host → 400, does not persist.** Real host, wrong port
  (`:9999`). Got `400`: `backend did not come back online: error sending
  request for url (...)` (`BackendState::Unreachable`) — reqwest's own
  connect-timeout fired rather than hanging indefinitely.
- **1.5 Response never leaks the secret.** `GET /api/backends` output
  grepped for `credential`/`config` — neither key present; `BackendView`
  only ever serializes id/name/kind/api_url/timestamps/status.

## 2. Live status (`GET /api/backends`)

- **2.1 Status is recomputed per request, not read from a stored column.**
  Confirmed indirectly: `uptime_secs` and `cpu` differ between the create
  response and a `GET` made ~10s later, both against the same row.
- **2.2 The served UI bundle actually contains the new components.** Fetched
  `/` then the referenced JS bundle over HTTP and grepped for `add backend`,
  `Connect a Proxmox`, `Generate an API token` — all present, i.e. this
  isn't just a build-log claim.

## 3. Not yet covered / open

- **3.1 Node lifecycle.** Create/destroy/clone-from-template/cloud-init are
  explicitly out of scope for this slice (per the user, deferred until a
  golden VM template exists — see TODO.md's standing "golden image"
  item). `Backend` the trait only has `status` today.
- **3.2 TLS verification is unconditionally disabled.**
  `ProxmoxBackend::new` always sets `danger_accept_invalid_certs(true)` —
  correct for this self-signed homelab box, but means a *compromised*
  Proxmox host (or a MITM on the LAN) with a self-signed cert is
  indistinguishable from the real one. No per-backend "verify TLS" toggle
  exists yet. Acceptable for a homelab today; revisit if a backend ever
  points at something on a less-trusted network.
- **3.3 No ticket/connection reuse.** Every `status()` call does a fresh
  HTTP request (no persistent connection pooling beyond whatever
  `reqwest::Client` does internally) — fine at today's call volume (a
  handful of backends, checked on page load), but would need attention if
  status checks become frequent/scheduled (e.g. a background poller).
- **3.4 Multi-node Proxmox clusters.** `config.node` picks one node out of
  whatever `GET /nodes` returns; a `Backend` row is implicitly scoped to
  exactly one node. Never tested against an actual multi-node cluster
  (this box is single-node) — the `find` logic should still work, but
  hasn't been proven against one.
- **3.5 Real API-token privilege scoping.** The bootstrapped test token used
  `privsep=0` (inherits the creating user's full permissions — here,
  `root@pam`). A token scoped down to only what node-status/lifecycle
  operations actually need hasn't been tried; worth revisiting once node
  lifecycle (3.1) defines the real permission set needed.
