# Test scenarios: Proxmox backend registration & status

Manual/exploratory test scenarios for the `Backend` trait
(`src/backend/`, `src/backend/proxmox/`), `POST`/`GET /api/backends`, and
(as of §7) node create/destroy/power. Scenarios in §1–§2 and §7 were run for
real against a live Proxmox VE 8 box (`10.88.111.10:8006`, single node
`proxmox`) on 2026-08-28/29, not simulated; §6 lists what's still open.

Related code: `src/backend/mod.rs`, `src/backend/proxmox/mod.rs`,
`src/api/backends.rs`, `src/api/nodes.rs`, `src/api/topologies.rs`,
`ui/src/components/backends/AddBackendForm.tsx`,
`ui/src/components/nodes/AddNodeForm.tsx`,
`ui/src/components/overview/BackendsSection.tsx`,
`ui/src/components/overview/NodesSection.tsx`.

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

## 3. Duplicate-target rejection (`POST /api/backends`, added 2026-08-28)

Found by the user manually: registering the same real Proxmox box twice
(once as `proxmox-lab` at `https://10.88.111.10:8006`, once as
`ProxmoxHome` at `https://10.88.111.10:8006/` — trailing slash, different
name) both succeeded, producing two unrelated-looking rows for one physical
target. `name` alone is `UNIQUE` in the DB, which doesn't catch this.

- **3.1 Same host+node under a different name/trailing-slash → 409, does
  not persist.** Fixed via `backend::target_key` (per-kind canonical
  identity — for Proxmox: lowercased, trailing-slash-trimmed URL + node
  name) checked against every existing row before persisting. Verified for
  real: registered the real box, then re-registered it as `ProxmoxHome`
  with a trailing slash on the same real token → `409 a 'proxmox' backend
  already points at this target: 'proxmox-lab'`, and `GET /api/backends`
  confirmed only one row exists.
- **3.2 Stored `api_url` is now normalized (trailing slash trimmed) before
  persisting**, so the DB itself doesn't accumulate cosmetically-different
  values for the same host either.

## 4. Missing memory/uptime on an otherwise-`online` backend (found by the
   user manually, root-caused 2026-08-28)

The user's second (duplicate, see §3) registration showed `state: "online"`
but every stat (`cpu`/`mem_*`/`disk_*`/`uptime_secs`) as `null`. Root-caused
for real, not guessed: created a deliberately unprivileged Proxmox API
token (`privsep=1`, no ACL granted) on the real box and queried
`GET /api2/json/nodes` with it directly — the response came back
`{"status":"online","id":"node/proxmox","node":"proxmox","type":"node","level":"","ssl_fingerprint":"..."}`,
i.e. Proxmox silently omits `cpu`/`mem`/`maxmem`/`disk`/`maxdisk`/`uptime`
entirely for a token lacking `Sys.Audit` on the node, rather than erroring
or reporting it non-online. (The full-access bootstrapped token used
elsewhere in these tests doesn't hit this.)

- **4.1 `parse_status` now surfaces this as a hint, not a silent blank
  row.** When `state == Online` but every stat field is `None`, `error` is
  set to a message naming the likely cause (needs `Sys.Audit`) — state
  stays `Online` (it genuinely is; we got a real authenticated response
  naming this exact node). Covered by a unit test using the real captured
  unprivileged-token fixture.
- Not fixed: nullnet-lab has no way to *request* a specific permission
  scope when the operator generates their own token outside the app — this
  can only ever detect and explain the gap after the fact, not prevent it.

## 5. Delete (`DELETE /api/backends/{id}`, added 2026-08-28)

Per the user's request: a backend must not be deletable while nodes still
exist on it (`nodes.backend_id` is `ON DELETE CASCADE`, so without a guard
the delete would silently take every node record down with it).

- **5.1 Delete refused while a node exists.** Inserted a real `topologies` +
  `nodes` row against a live-registered backend directly at the DB layer
  (no node-create endpoint exists yet), then `DELETE
  /api/backends/{id}` → `409 cannot delete: 1 node still exists on this
  backend`; backend still present in a following `GET /api/backends`.
- **5.2 Delete succeeds once the node is gone.** Removed the node row,
  retried the same `DELETE` → `204`, and the backend no longer appears in
  `GET /api/backends`.
- **5.3 Deleting an unknown id → 404**, not a silent no-op.
- Covered by unit tests (`api::backends::tests::check_deletable`,
  including the singular/plural wording) and a DB-level test
  (`db::tests::backend_node_count_reflects_reality_for_delete_guard`)
  proving the underlying node count is accurate, not just the arithmetic
  around it.

## 7. Node lifecycle (`POST`/`DELETE /api/nodes`, `POST /api/nodes/{id}/power`,
   added 2026-08-29, `phase-5-node-lifecycle` branch)

Live-verified end-to-end against the same real box (VMID 102 for the golden
template, 103 reused across attempts for the node) — every scenario below
was actually run, not just reasoned about, including four real bugs found
and fixed purely by watching real behavior diverge from what the code
assumed.

- **7.1 Create a node → clones the golden template, boots, gets a real
  IP.** `POST /api/nodes` against a `ready` golden template → `pending` →
  `provisioning` → `running`, with the node's `ip` matching a real DHCP
  lease on the lab's own subnet (`10.88.111.x`) — independently confirmed
  via `qm guest exec 103 -- ip -4 -br a` on the box itself, not just the
  app's own report. `qm config` also confirmed `ciuser: root`,
  `ipconfig0: ip=dhcp`, the correct (double-encoded on the wire, single
  round-trip decodes back to the real key) `sshkeys`, and `tags:
  nullnet-lab-node`.
- **7.2 Start/stop/restart.** All three `POST /api/nodes/{id}/power`
  actions verified individually against the running node — `qm status`
  matched the app's own `NodeView.status` after each one (`stopped` →
  `running` → `running` again after restart).
- **7.3 Delete a `running` node → VM destroyed, row gone, nothing else
  touched.** Confirmed via `qm list` before/after: VMID 103 gone, the
  box's other VMs (100, 101, 102, 122, 322) and the golden template
  untouched.
- **7.4 Delete a node mid-provisioning → job cancelled, VM torn down.**
  Deleted a node ~12s into provisioning (VM already cloned and booting,
  no IP reported yet) — `qm list` confirmed the VM gone afterward, same
  `AbortHandle`/`cleanup` mechanism `api::backends::delete_backend`
  already used for golden-template jobs, now shared via `NodeJobs`.
- **7.5 Deleting a backend still refuses while a node exists on it** (the
  existing §5 guard, re-confirmed with a real node in place this time, not
  just a hand-inserted DB row) — `409`, then succeeds once the node is
  gone, and tears down the golden template's own VM too (§6.5's original
  cleanup path, still working).

**Four real bugs found and fixed along the way, each confirmed independently
against the real box (`qm`/`qm guest exec`), not inferred from the app's own
logs alone:**

1. **`wait_for_poweroff` (golden template) accepted a stale `stopped`
   reading.** Right after `qmstart`'s task itself reports `OK`,
   `status/current` can still momentarily reflect the *pre-start* stopped
   state — the very first poll could read that and declare the golden
   template done before it had even booted, racing ahead into
   `qmtemplate` while the VM was still installing, which then failed for
   real once the VM actually came up (`you can't convert a VM to template
   if VM is running`). Fixed by requiring an observed `running` reading
   before a later `stopped` counts.
2. **`destroy_vm`'s purge-delete could silently no-op right after
   `stop_vm`.** A `DELETE .../qemu/{vmid}?purge=1` issued immediately
   after `stop_vm`'s own task reports done occasionally created no
   `qmdestroy` task at all (confirmed via `pvenode task list` showing a
   `qmstop` with nothing after it) — Proxmox doesn't always finish
   releasing the VM's lock in the same instant the stop task is marked
   complete. Fixed with a short retry (up to 3 attempts, 2s apart).
3. **Proxmox's `sshkeys` config parameter needs *double* percent-encoding.**
   Sending the raw public key through the normal single-encoding form (as
   every other parameter uses) got `400 Parameter verification failed` /
   `invalid format - invalid urlencoded string: <the raw key>` — Proxmox
   url-decodes this one field an extra time on top of the HTTP layer's own
   decode, so what needs to survive *that* decode is a validly
   percent-encoded string. Fixed by pre-encoding the key once before
   `api_post`'s own encoding runs.
4. **A cloned node's real NIC was indistinguishable from `docker0` by name
   alone, and separately never got a DHCP lease at all until `ipconfig0`
   was set explicitly.** Two compounding issues found via `qm guest exec
   103 -- ip a`/`cloud-init status --long`: (a) the golden template
   installs Docker, so every clone also has a `docker0` bridge with its
   own non-loopback IPv4 (`172.17.0.1`) — a "just skip lo" interface
   filter happily returned that instead of waiting for the real NIC.
   Fixed by matching the guest agent's reported interface against the
   clone's actual `net0` MAC (read back from its config, retried a few
   times for the same "task done, side effect not yet visible" reason as
   bug #2) instead of guessing by name. (b) Proxmox's own auto-generated
   cloud-init drive sets `dsmode: net` in its meta-data, under which
   cloud-init does not configure networking itself at all — leaving
   `ipconfig0` unset (which does mean "DHCP" for the golden template's own
   *hand-built* NoCloud ISO, a genuinely different mechanism) left the
   real NIC administratively **down**, not just unleased. Fixed by
   explicitly setting `ipconfig0=ip=dhcp` on every clone.

## 6. Not yet covered / open

- **6.1 Node lifecycle.** ~~Create/destroy/clone-from-template/cloud-init
  are explicitly out of scope for this slice~~ — implemented and
  live-verified 2026-08-29, see §7. Still open: a per-node static-IP
  override (DHCP-only for now), and Phase 6's actual deploy-onto-node step.
- **6.2 TLS verification is unconditionally disabled.**
  `ProxmoxBackend::new` always sets `danger_accept_invalid_certs(true)` —
  correct for this self-signed homelab box, but means a *compromised*
  Proxmox host (or a MITM on the LAN) with a self-signed cert is
  indistinguishable from the real one. No per-backend "verify TLS" toggle
  exists yet. Acceptable for a homelab today; revisit if a backend ever
  points at something on a less-trusted network.
- **6.3 No ticket/connection reuse.** Every `status()` call does a fresh
  HTTP request (no persistent connection pooling beyond whatever
  `reqwest::Client` does internally) — fine at today's call volume (a
  handful of backends, checked on page load), but would need attention if
  status checks become frequent/scheduled (e.g. a background poller).
- **6.4 Multi-node Proxmox clusters.** `config.node` picks one node out of
  whatever `GET /nodes` returns; a `Backend` row is implicitly scoped to
  exactly one node. Never tested against an actual multi-node cluster
  (this box is single-node) — the `find` logic should still work, but
  hasn't been proven against one.
- **6.5 Real API-token privilege scoping.** The bootstrapped test token used
  `privsep=0` (inherits the creating user's full permissions — here,
  `root@pam`). A token scoped down to only what node-status/lifecycle
  operations actually need hasn't been tried; worth revisiting once node
  lifecycle (6.1) defines the real permission set needed. §4 shows exactly
  what happens if it's under-scoped (stats go missing, now at least
  surfaced with a reason). *(Hit for real 2026-08-28, not just anticipated:
  the user registered this same box with a deliberately narrower token for
  an actual deployment — missing `Sys.Audit` per §4 as expected, but also
  403ing the golden-template job with `Permission check failed
  (/storage/local, Datastore.Allocate)`. Root cause: the job used to
  auto-enable the `import` content type on the image storage via `PUT
  /storage/{storage}` when missing, which needs `Datastore.Allocate` — a
  real storage-config permission well beyond what creating/importing/
  booting a VM should need. Fixed by making that check read-only: it now
  fails with a one-time manual fix instead of trying to silently grant
  itself more access — see `backend::proxmox::golden_template::
  check_import_content_enabled` and TODO.md's golden-template entry. Node
  lifecycle's real minimal permission set (this bullet's original ask) is
  still open.)*
