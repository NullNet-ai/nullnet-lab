# Test scenarios: builder selection & the capability gate

Manual/exploratory test scenarios for the builder-kind picker
(`/api/builder-config`) and the hardware/software capability gate
(`capability::check`, `Builder::hardware_minimums`/`preflight`,
`/api/capability`). Written down here because most of these can't be
exercised by a unit test against fake `Stats` — they depend on the actual
machine/container the process is running on, or on state changes between
process restarts. None of these are automated yet; this file is the
checklist to work through by hand (see the TODO.md item to verify on a real
VM).

Related code: `src/capability.rs`, `src/builder/mod.rs`,
`src/builder/local/`, `src/main.rs` (`set_builder_config`, startup gate),
`ui/src/App.tsx`.

## 1. Happy paths (should already be covered by existing manual testing)

- **1.1 Fresh start, no builder configured.** `GET /api/builder-config`
  returns `kind: null`. `GET /api/capability` returns `software: null` and
  a `hardware` report checked against `capability::BASELINE` (lenient).
  UI shows the picker, no status panel error.
- **1.2 Pick `local` on adequate hardware.** `POST /api/builder-config
  {"kind":"local"}` returns 204 and persists. `GET /api/capability`
  afterwards reports `software.builder == "local"` and hardware checked
  against `LocalBuilder::hardware_minimums()` (stricter than baseline).
- **1.3 Restart after picking `local`.** Process re-resolves the builder
  from the DB at startup (`builder::from_db`), re-runs the hard gate at
  the stricter thresholds, and (if it passes) serves normally.
- **1.4 Software gate on a machine without the local toolchain.** `local`
  configured, hardware passes, but `preflight()` reports missing
  prerequisites (nightly, bpf-linker, node, etc.) — process still starts,
  `/api/capability` shows `software.ok == false` with the real missing
  list, UI shows "LOCKED" + reasons rather than blocking anything.

## 2. Pick-time rejection (added 2026-08-27)

- **2.1 Picking `local` on hardware below `LocalBuilder`'s minimums is
  rejected.** `POST /api/builder-config {"kind":"local"}` on a machine
  that fails `capability::check(&LocalBuilder.hardware_minimums())` must
  return **400**, with a body naming the real failed reasons (not just a
  bare status code), and must **not** write the row — a following `GET
  /api/builder-config` still shows `kind: null`.
  - Status: implemented and covered by a normal (adequate-hardware)
    regression run; **not yet verified against genuinely insufficient
    hardware** — see §4.
- **2.2 Picking an unknown `kind` string is rejected before the hardware
  check runs.** `POST /api/builder-config {"kind":"bogus"}` → 400 from
  `builder::from_kind`, independent of this machine's capability.
- **2.3 UI surfaces the real rejection text.** When `save()` gets a
  non-2xx response, the error shown to the operator is the response body
  (`await res.text()`), not a generic "save failed (400)".

## 3. Residual self-lockout risks (open — not yet closed by code)

These are gaps discussed 2026-08-27/28 that the pick-time check in §2
does **not** cover. Each is a way the *hard startup gate* (`main()`'s
`anyhow::bail!` when `!hw_report.ok`) could still refuse to start after a
builder was validly picked — which is worse than a rejected pick, because
it happens before the router exists, so there is no UI "change" control to
recover with; the only way back is editing the `builder_config` row by
hand (or its equivalent, e.g. deleting the DB file).

- **3.1 Resource drift after a valid pick.** Pick `local` while the
  machine legitimately meets the minimums, then reduce available
  RAM/disk/CPU afterwards (VM resize, another process consuming memory,
  disk fills up) without changing `builder_config`. Expect: next restart
  hits the startup `bail!` with no recovery path from the UI.
  - Not fixed. Candidate fix discussed: make the startup hard-gate
    non-fatal when only the *configured* builder's stricter minimums fail
    while `capability::BASELINE` still passes — start in a degraded state
    (router/UI reachable, build capability locked) instead of refusing to
    start outright. Proposed to the user 2026-08-27; **not yet
    implemented, no decision made**.
- **3.2 `builder_config` row set outside the API.** Anything that writes
  the `builder_config` table directly (manual SQL, a future migration, a
  restore from another machine's DB) bypasses `set_builder_config`'s
  hardware check entirely. Expect: same failure mode as 3.1 on next
  start.
  - Not fixed. Same candidate fix as 3.1 would also cover this, since it
    changes what happens at *startup* regardless of how the row got
    there, rather than trying to guard every write path.
- **3.3 `sysinfo`/cgroup measurement blind spot.** `sysinfo` reads
  `/proc/meminfo` on Linux, which Docker does not rewrite to reflect a
  container's `--memory` cgroup limit by default. Reproduced live: `docker
  run --memory=300m` did not change what `capability::check` measured —
  it still saw the host's real total RAM. Two distinct risks follow:
  - A container/VM with a *real* memory limit below `local`'s floor could
    still pass the hardware gate and let a build get scheduled that then
    fails or OOMs partway through instead of being refused up front.
  - The inverse can't be validated either: this is also why scenario 4
    below (deliberately triggering the hard gate to prove it rejects
    insufficient hardware) couldn't be reproduced in a plain
    memory-limited container.
  - Not fixed — tracked in TODO.md as "verify on a real resource-constrained
    VM". Needs either a cgroup-aware reading of the memory limit, or
    accepting this as a known limitation and verifying real behavior on
    an actual small VM instead of a container.

## 4. Needs a real VM to verify (can't reproduce in a plain container)

- **4.1 Startup hard gate actually refuses to start on genuinely
  insufficient hardware.** Attempted via `docker run --memory=300m`;
  didn't work, see 3.3. Needs a real VM (or another way to actually
  constrain visible `/proc/meminfo`, e.g. a VM with a small real memory
  allocation, or `LD_PRELOAD`/namespace tricks that fake `sysinfo`'s
  source) sized below `LocalBuilder`'s RAM floor (6 GB). Expect: process
  prints the FAILED hardware report and exits non-zero before the router
  ever comes up.
- **4.2 Pick-time rejection (§2.1) actually rejects on genuinely
  insufficient hardware.** Same VM as 4.1, but tested against the running
  API instead of at startup: `POST /api/builder-config {"kind":"local"}`
  should 400 rather than persisting. This is the one that most directly
  needs verifying, since it's the newest/least-exercised code path.
